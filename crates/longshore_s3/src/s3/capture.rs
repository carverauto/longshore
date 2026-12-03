// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The head of each operation's last answer, kept as it was received, and
//! its body when nothing else holds it: what [`S3::said_head`] gives back.
//!
//! The HTTP client keeps a response's head only until its connection
//! carries another request, which may be before the operation is polled.
//! So each attempt's answer is copied, when the attempt ends, into a region
//! of a table allocated with the store: one region for each slot, and one
//! for the operation `poll` returned last. Polling swaps the polled slot's
//! region with that one, so nothing is copied twice.

use super::said_head::SaidHead;
use super::*;

/// What a region holds.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct Kept {
    /// The answer's status; 0 when there was none.
    pub(super) status: u16,
    /// Bytes of the head kept: whole lines from its start.
    pub(super) head_len: u32,
    /// Every line of the head was kept.
    pub(super) complete: bool,
    pub(super) body: BodyKept,
}

/// Where an answer's body is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum BodyKept {
    /// Kept after the head: this many bytes.
    Here(u32),
    /// In the buffer the operation was given: this many bytes.
    InBuffer(u32),
    /// This many bytes, which did not fit where they could be kept.
    NotKept(u32),
}

impl Kept {
    /// No answer.
    const NONE: Kept = Kept {
        status: 0,
        head_len: 0,
        complete: true,
        body: BodyKept::Here(0),
    };

    fn len(self) -> usize {
        let here = match self.body {
            BodyKept::Here(n) => n,
            BodyKept::InBuffer(_) | BodyKept::NotKept(_) => 0,
        };
        (self.head_len + here) as usize
    }
}

/// Each slot's last answer, and the polled operation's.
pub(super) struct Captures {
    /// Bytes in a region.
    size: usize,
    bytes: Box<[u8]>,
    kept: Box<[Kept]>,
    /// The region of each slot.
    region: Box<[u16]>,
    /// The region of the operation `poll` returned last.
    polled: u16,
}

impl Captures {
    /// Regions of `size` bytes for `slots` slots and the polled operation.
    pub(super) fn new(slots: usize, size: usize) -> Captures {
        Captures {
            size,
            bytes: vec![0; (slots + 1) * size].into_boxed_slice(),
            kept: vec![Kept::NONE; slots + 1].into_boxed_slice(),
            region: (0..slots as u16).collect(),
            polled: slots as u16,
        }
    }

    fn room(&mut self, region: u16) -> &mut [u8] {
        let at = usize::from(region) * self.size;
        &mut self.bytes[at..at + self.size]
    }

    /// The operation in slot `i` was polled: its answer becomes the
    /// polled one, and the slot starts again with none.
    pub(super) fn polled(&mut self, i: usize) {
        core::mem::swap(&mut self.region[i], &mut self.polled);
        self.forget(i);
    }

    /// Slot `i` is free again, and its answer is forgotten.
    pub(super) fn forget(&mut self, i: usize) {
        self.kept[usize::from(self.region[i])] = Kept::NONE;
    }

    /// What the polled operation's last answer said.
    pub(super) fn said(&self) -> SaidHead<'_> {
        let kept = self.kept[usize::from(self.polled)];
        let at = usize::from(self.polled) * self.size;
        SaidHead::new(&self.bytes[at..at + kept.len()], kept)
    }

    /// Slot `i`'s answer, in a model checker's digest: what it holds and
    /// its bytes, not which region holds them.
    #[cfg(feature = "sim")]
    pub(super) fn digest_slot(&self, i: usize, d: &mut longshore_common::sim::digest::Digester) {
        self.digest_region(self.region[i], d);
    }

    /// The polled operation's answer, in a model checker's digest.
    #[cfg(feature = "sim")]
    pub(super) fn digest_polled(&self, d: &mut longshore_common::sim::digest::Digester) {
        self.digest_region(self.polled, d);
    }

    #[cfg(feature = "sim")]
    fn digest_region(&self, region: u16, d: &mut longshore_common::sim::digest::Digester) {
        let kept = self.kept[usize::from(region)];
        let at = usize::from(region) * self.size;
        d.add(&kept);
        d.add(&self.bytes[at..at + kept.len()]);
    }
}

impl S3 {
    /// Keep what the answer in `result` to slot `s`'s attempt said: its
    /// head, whole lines up to the size of a region, and its body if the
    /// HTTP client kept it beside the head and it fits after it. No answer
    /// keeps nothing.
    pub(super) fn capture<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        s: &Slot,
        result: Result<client::Response, Error>,
    ) {
        let region = self.captures.region[i];
        let Ok(r) = result else {
            self.captures.kept[usize::from(region)] = Kept::NONE;
            return;
        };
        let head = self.client.response_head(io, r.conn());
        let room = self.captures.room(region);
        // Whole lines only: cut after the last line end that fits.
        let complete = head.len() <= room.len();
        let head_len = if complete {
            head.len()
        } else {
            head[..room.len()]
                .windows(2)
                .rposition(|w| w == b"\r\n")
                .map_or(0, |at| at + 2)
        };
        room[..head_len].copy_from_slice(&head[..head_len]);
        // A stat's buffer takes a copy of the head; the client had none.
        let buffered = s.response_buf.is_some() && s.kind != Kind::Stat;
        let body = if buffered {
            BodyKept::InBuffer(r.body_len())
        } else {
            let doc = self.client.discarded_body(io, r.conn());
            let after = &mut self.captures.room(region)[head_len..];
            if doc.len() == r.body_len() as usize && doc.len() <= after.len() {
                after[..doc.len()].copy_from_slice(doc);
                BodyKept::Here(r.body_len())
            } else {
                BodyKept::NotKept(r.body_len())
            }
        };
        self.captures.kept[usize::from(region)] = Kept {
            status: r.status(),
            head_len: head_len as u32,
            complete,
            body,
        };
    }
}
