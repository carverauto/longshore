// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The answers of the explorations of the modes, judged as a client
//! would judge them: one whole answer, its status one the call may be
//! given, a read's bytes and ETag of one version; and a read bound to see
//! the change not the old version.

use crate::modes_drive::STALE_IN_PERIOD;
use crate::modes_drive::{object, Call, Moded, Setup, NEW_BOUND, NEW_FREE, OLD_FREE};
use crate::peer::End;

/// An answer read off the wire: its status, its ETag, its body, which is
/// as long as its head says.
pub struct Answer<'a> {
    pub status: u16,
    pub etag: Option<&'a [u8]>,
    pub body: &'a [u8],
}

/// The one whole answer `bytes` are, if they are one.
pub fn answer(bytes: &[u8]) -> Option<Answer<'_>> {
    let end = bytes.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let head = std::str::from_utf8(&bytes[..end]).ok()?;
    let status = head.strip_prefix("HTTP/1.1 ")?.get(..3)?.parse().ok()?;
    let (mut length, mut etag) = (0, None);
    for line in head.split("\r\n").skip(1) {
        if let Some(n) = line.strip_prefix("Content-Length: ") {
            length = n.parse().ok()?;
        } else if let Some(tag) = line.strip_prefix("ETag: ") {
            etag = Some(tag.as_bytes());
        }
    }
    let body = &bytes[end..];
    (body.len() == length).then_some(Answer { status, etag, body })
}

/// What a read was given.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Read {
    /// Version `v`, bytes and ETag.
    Version(u8),
    /// No object: a delete was seen.
    Gone,
    /// 503: try again.
    Busy,
    /// Bytes of two versions, or an ETag not its bytes'.
    Mixed,
    /// Anything else.
    Wrong,
}

impl Moded {
    /// Judge every client that is done.
    pub fn judge(&mut self, setup: &Setup) {
        for i in 0..setup.peers() {
            let Some(call) = setup.call(i) else {
                continue;
            };
            let p = &self.run.world.peers[i];
            if !p.done() {
                continue;
            }
            let whole = matches!(p.end, Some(End::Finished | End::Whole));
            let got = answer(self.run.world.received(i)).filter(|_| whole);
            let Some(got) = got else {
                self.run.wrong = true;
                continue;
            };
            let fine = match call {
                Call::Get => {
                    let read = self.read(&got, setup.deletes());
                    self.weigh(i, read);
                    read != Read::Wrong
                }
                Call::Put => {
                    got.status == 503 || (got.status == 200 && got.etag == Some(&self.etags[1]))
                }
                Call::Delete => matches!(got.status, 204 | 503),
            };
            self.run.wrong |= !fine;
        }
    }

    fn read(&self, got: &Answer<'_>, deletes: bool) -> Read {
        match got.status {
            200 => {
                let bytes = (0..2).find(|v| got.body == object(*v));
                let etag = (0..2).find(|v| got.etag == Some(&self.etags[usize::from(*v)]));
                match (bytes, etag) {
                    (Some(v), Some(e)) if v == e => Read::Version(v),
                    _ => Read::Mixed,
                }
            }
            404 if deletes => Read::Gone,
            503 => Read::Busy,
            _ => Read::Wrong,
        }
    }

    /// The read of client `i` was given `read`: the properties it bears
    /// on, and the cases it reaches.
    fn weigh(&mut self, i: usize, read: Read) {
        let (bound, after) = (self.bound & (1 << i) != 0, self.after & (1 << i) != 0);
        let new = matches!(read, Read::Version(1) | Read::Gone);
        let old = read == Read::Version(0);
        self.stale |= bound && old;
        self.mixed |= read == Read::Mixed;
        let cases = &mut self.run.cases;
        match (bound, old, new) {
            (true, _, true) => *cases |= NEW_BOUND,
            (false, true, _) => *cases |= OLD_FREE,
            (false, _, true) => *cases |= NEW_FREE,
            _ => {}
        }
        if after && !bound && old {
            *cases |= STALE_IN_PERIOD;
        }
    }
}
