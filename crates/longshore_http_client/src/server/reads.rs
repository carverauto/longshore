// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Reading an object, GET or HEAD: what refuses a read, in the order S3
//! checks it, and the answers that serve the object, whole, in part or
//! not modified.

use super::conditions::Outcome;
use super::errors::{
    invalid_argument, invalid_request, S3Error, INVALID_RANGE, NO_SUCH_VERSION, PRECONDITION_FAILED,
};
use super::identity::Lines;
use super::query::Part;
use super::*;

/// Why a read of a stored key is not served as usual.
enum Refusal {
    /// The key's current version is a delete marker.
    Marker,
    /// The request names another version.
    Version,
    /// An error document.
    Error(S3Error),
    /// The object has not changed since the client's copy.
    NotModified,
}

impl Server {
    /// Serve the object at `found`, whole or the range asked for; HEAD
    /// sends no body, `TruncateBody` sends half of it, `FlipBit` damages
    /// one byte of it, `HalfRange` serves half the range asked for and
    /// `IgnoreRange` the whole object for any.
    pub(super) fn get<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        c: &Conn,
        found: Option<usize>,
        behavior: Behavior,
    ) {
        let Some(slot) = found else {
            // Google Cloud Storage's answer is its status alone.
            if c.bearer {
                return self.status(io, i, 404, "Not Found", 0, 0, false);
            }
            if self.object_lock.is_some()
                && c.asked.version != 0
                && self.find(&c.target[..c.target_len]).is_some()
            {
                return self.s3_error(io, i, &NO_SUCH_VERSION);
            }
            return self.no_such_key(io, i);
        };
        match self.read_refusal(c, slot) {
            None => self.serve(io, i, c, slot, behavior),
            Some(Refusal::Marker) => {
                self.conns[i].asked.set_reply(slot as u32);
                self.no_such_key(io, i);
            }
            Some(Refusal::Version) => self.status(io, i, 404, "Not Found", 0, 0, false),
            Some(Refusal::Error(e)) => self.s3_error(io, i, &e),
            Some(Refusal::NotModified) => self.not_modified(io, i, slot),
        }
    }

    /// Why a read of object `slot` by the request `c` is not served as
    /// usual, if it is not.
    fn read_refusal(&self, c: &Conn, slot: usize) -> Option<Refusal> {
        let o = &self.objects[slot];
        if self.refused(&c.asked, slot).is_some() {
            return Some(Refusal::Version);
        }
        if o.kept.marker {
            return Some(Refusal::Marker);
        }
        if let Some(why) = self.customer_refused(&c.asked, slot) {
            return Some(Refusal::Error(invalid_request(why)));
        }
        if c.query.part != Part::Whole && c.range_sent {
            return Some(Refusal::Error(invalid_request(
                "Cannot specify both Range header and partNumber query parameter",
            )));
        }
        if c.query.part == Part::Bad {
            return Some(Refusal::Error(invalid_argument(
                "Part number must be an integer between 1 and 10000, inclusive",
            )));
        }
        match c.conditions.judge_read(&o.tag) {
            Outcome::Proceed => {}
            Outcome::Failed => return Some(Refusal::Error(PRECONDITION_FAILED)),
            Outcome::NotModified => return Some(Refusal::NotModified),
        }
        // Objects are not assembled from parts here: the first is the whole.
        let part_missing = matches!(c.query.part, Part::Number(n) if n != 1);
        part_missing.then_some(Refusal::Error(S3Error {
            status: 416,
            reason: "Requested Range Not Satisfiable",
            code: "InvalidPartNumber",
            message: "The requested partnumber is not satisfiable",
        }))
    }

    /// Serve object `slot`, which nothing refused.
    fn serve<IO: Io>(&mut self, io: &mut IO, i: usize, c: &Conn, slot: usize, behavior: Behavior) {
        let truncate = behavior == Behavior::TruncateBody;
        let is_get = &c.method[..c.method_len] == b"GET";
        self.conns[i].reply_object = Some(slot as u32);
        self.conns[i].reply_overrides = c.query.overrides;
        self.conns[i].asked.set_reply(slot as u32);
        let o = &self.objects[slot];
        let room = self.cfg.buffer_size() as usize;
        let heeded = behavior != Behavior::IgnoreRange && c.query.part == Part::Whole;
        // A range of an object that starts past its end, or of none of its
        // bytes, S3 refuses.
        let past = c.range.is_some_and(|(a, b)| a <= b && a >= o.len);
        if heeded && o.len > 0 && (past || c.suffix == Some(0)) {
            return self.s3_error(io, i, &INVALID_RANGE);
        }
        // The first part is the whole object, served as a range of it.
        let range = match c.query.part {
            Part::Number(_) if o.len > 0 => Some((0, o.len - 1)),
            // A HEAD of a range is answered as its GET, without the bytes.
            Part::Number(_) | Part::Whole | Part::Bad => match c.suffix {
                Some(n) if heeded && o.len > 0 => Some((o.len.saturating_sub(n), o.len - 1)),
                Some(_) => None,
                None => c.range.filter(|(a, b)| a <= b && *a < o.len && heeded),
            },
        };
        // A satisfiable range is served as 206 with just those bytes.
        if let Some((a, b)) = range {
            let b = b.min(o.len - 1);
            let b = if behavior == Behavior::HalfRange && is_get {
                a + (b - a) / 2
            } else {
                b
            };
            let n = (b - a + 1) as usize;
            if is_get && n > room {
                return self.status(io, i, 500, "Internal Server Error", 0, 0, false);
            }
            self.conns[i].asked.set_reply_range(a, b);
            let send = if is_get { n } else { 0 };
            io.buf(self.body_buf(i))[..send]
                .copy_from_slice(&o.data[a as usize..a as usize + send]);
            flip(io.buf(self.body_buf(i)), send, behavior);
            let cut = truncate && is_get;
            let send = if cut { send / 2 } else { send };
            return self.status(io, i, 206, "Partial Content", n as u64, send as u32, cut);
        }
        // An object assembled from parts may be larger than one buffer.
        if is_get && o.len as usize > room {
            return self.status(io, i, 500, "Internal Server Error", 0, 0, false);
        }
        if is_get {
            io.buf(self.body_buf(i))[..o.len as usize].copy_from_slice(&o.data[..o.len as usize]);
            flip(io.buf(self.body_buf(i)), o.len as usize, behavior);
        }
        // S3 returns a checksum only when asked; Google Cloud Storage always does.
        self.conns[i].reply_checksum = o
            .checksum
            .filter(|sum| c.checksum_mode || sum[8..] == [0; 4]);
        let len = o.len;
        let send = if !is_get {
            0
        } else if truncate {
            len / 2
        } else {
            len
        };
        self.status(io, i, 200, "OK", u64::from(len), send, truncate);
    }

    /// Answer 304 Not Modified about object `slot`: no body and no length,
    /// and of its lines those RFC 9110 §15.4.5 asks for and S3 sends.
    fn not_modified<IO: Io>(&mut self, io: &mut IO, i: usize, slot: usize) {
        let limit = self.cfg.head_max() as usize;
        let buf = &mut io.buf(self.head_buf(i))[..limit];
        let mut w = HeadWriter::response(buf, 304, "Not Modified");
        let o = &self.objects[slot];
        let _: &mut HeadWriter<'_> = w.header("ETag", &o.tag);
        let _: &mut HeadWriter<'_> = w.header("Last-Modified", describing::LAST_MODIFIED);
        for (name, value) in describing::lines(&o.describing[..o.describing_len]) {
            let kept = ["cache-control", "content-location", "expires", "vary"];
            if kept.iter().any(|k| name.eq_ignore_ascii_case(k)) {
                let _: &mut HeadWriter<'_> = w.header(name, value);
            }
        }
        self.conns[i]
            .asked
            .set_reply_lines(slot as u32, Lines::NotModified);
        self.identify(&mut w, i);
        self.charge(&mut w, i);
        let written = w.finish();
        self.send_head(io, i, written.ok(), 0, false);
    }
}

/// Flip the lowest bit of byte `at` of the first `len` bytes of `body`, if
/// `behavior` asks for it and the body reaches that far.
pub(super) fn flip(body: &mut [u8], len: usize, behavior: Behavior) {
    if let Behavior::FlipBit(at) = behavior {
        if let Some(b) = body[..len].get_mut(at as usize) {
            *b ^= 1;
        }
    }
}
