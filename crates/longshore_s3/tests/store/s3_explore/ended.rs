// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! An operation's end, judged against what was asked and what the server
//! holds.

use super::{Call, World, KEYS, LEN, RX};
use crate::creds_world::TX;
use longshore_common::io::Io;
use longshore_s3::s3::{Done, Fatal, Outcome};

impl World {
    /// An operation's end, judged.
    pub(super) fn ended(&mut self, d: &Done) -> Result<(), String> {
        let t = d.token() as usize;
        let Some(op) = self.submitted.get(t) else {
            return Err(format!("{d:?} for no operation"));
        };
        if self.done.iter().any(|e| e.token() == d.token()) {
            return Err(format!("{d:?} ended twice"));
        }
        if d.attempts() > self.attempts_max {
            return Err(format!(
                "{d:?} took more than {} attempts",
                self.attempts_max
            ));
        }
        let op = *op;
        // Every store writes the same bytes, so what the server holds and
        // what a fetch returns are those bytes or nothing, whatever the
        // order of operations on a key.
        let sent = self.io.buf(TX)[..LEN as usize].to_vec();
        let held = self
            .server
            .object(&format!("/{}", KEYS[op.key]))
            .map(<[u8]>::to_vec);
        let erased = self
            .submitted
            .iter()
            .any(|o| o.key == op.key && o.call == Call::Erase);
        match (op.call, d.outcome()) {
            (Call::Store, Outcome::Stored) if !erased && held.as_deref() != Some(&sent[..]) => {
                return Err(format!("{d:?}: stored, and the server holds {held:?}"));
            }
            (Call::Fetch, Outcome::Fetched { len, verified }) => {
                if self.io.buf(RX)[..len as usize] != sent[..] {
                    return Err(format!("{d:?}: fetched other bytes than were stored"));
                }
                // Every store sends its checksum and the server keeps it,
                // so every object fetched has one to be checked against.
                if !verified {
                    return Err(format!("{d:?}: fetched and not checked"));
                }
            }
            (_, Outcome::Fatal(Fatal::Status(403))) => {
                return Err(format!(
                    "{d:?}: a caller's request refused for its signature"
                ));
            }
            _ => {}
        }
        Ok(())
    }
}
