// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Rereading the key file on the backend's clock, as the origin's store
//! rereads its credentials file: one read of the whole file into the
//! table's buffer, parsed into the spare table, which replaces the one in
//! use only if it parsed and differs.

use super::{parse, KeyFault, KeyFileError, Keys, Reread};
use longshore_common::io::{Completion, Io, Op, Token};

impl Keys {
    /// Start a read of the key file if one is due at `now_ns` (the
    /// backend's `now_ns`). A read that cannot be submitted is counted as
    /// a failure and tried again a reread later.
    pub fn poll<IO: Io>(&mut self, io: &mut IO, now_ns: u64) {
        let Reread::Idle { at } = self.state else {
            return;
        };
        if now_ns < at {
            return;
        }
        let read = Op::ReadFile {
            file: self.file,
            buf: self.buf,
            off: 0,
            len: self.read_len,
        };
        match io.submit(Token::new(self.sizes.token_base), read) {
            Ok(()) => self.state = Reread::Reading,
            Err(_) => {
                self.counts.failures += 1;
                self.state = Reread::Idle {
                    at: now_ns.saturating_add(self.sizes.reread_ns),
                };
            }
        }
    }

    /// Feed a completion. Returns false if it is not the table's.
    pub fn on_completion<IO: Io>(&mut self, io: &mut IO, c: Completion) -> bool {
        if c.token().get() != self.sizes.token_base {
            return false;
        }
        if self.state == Reread::Reading {
            self.state = Reread::Idle {
                at: io.now_ns().saturating_add(self.sizes.reread_ns),
            };
            self.on_read(io, c.result());
        }
        true
    }

    /// The file was read (or not): `result` bytes of it are in the buffer.
    fn on_read<IO: Io>(&mut self, io: &mut IO, result: i32) {
        // A read that filled the whole request may have cut the file short.
        let read = usize::try_from(result)
            .ok()
            .filter(|n| *n < self.read_len as usize);
        let Some(n) = read else {
            self.fail(KeyFileError::new(0, KeyFault::Unread));
            return;
        };
        let spare = 1 - self.live;
        let text = io.buf(self.buf).get(..n).unwrap_or_default();
        match parse::parse(text, &mut self.tables[spare]) {
            Ok(()) => {
                self.counts.rereads += 1;
                self.adopt(spare);
            }
            Err(e) => self.fail(e),
        }
    }

    fn fail(&mut self, e: KeyFileError) {
        self.counts.failures += 1;
        self.last_failure = Some(e);
    }
}

#[cfg(test)]
#[path = "reread_tests.rs"]
mod tests;
