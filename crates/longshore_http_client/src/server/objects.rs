// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Carrying out one request against the object table. Scripted misbehaviour
//! is in `scripted`, reads in `reads`, deletes in `deletes` and tags in
//! `tagging`.

use super::errors::{invalid_argument, invalid_request, ACCESS_DENIED, PRECONDITION_FAILED};
use super::*;

impl Server {
    /// A complete request has been read; its body, if any, is in the body buffer.
    pub(super) fn handle<IO: Io>(&mut self, io: &mut IO, i: usize) {
        self.requests += 1;
        let behavior = self.next_behavior();
        if self.misbehave(io, i, behavior) {
            return;
        }
        let c = self.conns[i];
        if !c.authorized {
            let doc = b"<?xml version=\"1.0\"?><Error><Code>InvalidAccessKeyId</Code></Error>";
            return self.document(io, i, 403, "Forbidden", doc);
        }
        if c.owner_refused {
            return self.s3_error(io, i, &ACCESS_DENIED);
        }
        if c.query.bad {
            return self.s3_error(
                io,
                i,
                &invalid_argument("Header value cannot be represented using ISO-8859-1."),
            );
        }
        if c.query.conflicting {
            return self.s3_error(io, i, &invalid_request("Conflicting query subresources."));
        }
        let apply_then_close = behavior == Behavior::ApplyThenClose;
        if self.handle_special(io, i, &c, behavior, apply_then_close) {
            return;
        }
        let target = &c.target[..c.target_len];
        let found = if self.object_lock.is_some() && c.asked.version != 0 {
            self.find_version(target, c.asked.version)
        } else {
            self.find(target)
        };
        if c.query.tagging {
            return self.tagging(io, i, &c, found, apply_then_close);
        }
        match &c.method[..c.method_len] {
            b"PUT" => self.put(io, i, &c, found, apply_then_close),
            b"GET" | b"HEAD" => self.get(io, i, &c, found, behavior),
            b"DELETE" => self.delete(io, i, &c, found, apply_then_close),
            _ => self.status(io, i, 405, "Method Not Allowed", 0, 0, true),
        }
    }

    fn handle_special<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        c: &Conn,
        behavior: Behavior,
        apply_then_close: bool,
    ) -> bool {
        let target = &c.target[..c.target_len];
        let method = &c.method[..c.method_len];
        let is_listing = target.starts_with(b"/?")
            && target[2..]
                .split(|b| *b == b'&')
                .any(|pair| pair == b"list-type=2");
        let is_object_lock_cfg = target.starts_with(b"/?")
            && target[2..]
                .split(|b| *b == b'&')
                .any(|pair| pair == b"object-lock" || pair == b"object-lock=");
        if method == b"POST" && target == b"/?delete=" {
            self.erase_many(io, i);
        } else if is_object_lock_cfg {
            match method {
                b"GET" => self.get_object_lock_config(io, i),
                b"PUT" => self.put_object_lock_config(io, i, c, apply_then_close),
                _ => self.status(io, i, 405, "Method Not Allowed", 0, 0, true),
            }
        } else if method == b"PUT" && c.copy_source_len > 0 && !c.query.about_object() {
            // A copy: unless a subresource names what the PUT is about,
            // which S3 answers whatever copy header comes with it.
            self.copy(io, i, apply_then_close);
        } else if method == b"GET" && is_listing {
            self.list(io, i);
        } else if self.multipart(io, i, behavior) {
            // answered
        } else if c.query.retention {
            self.handle_retention(io, i, c, apply_then_close);
        } else if c.query.legal_hold {
            self.handle_legal_hold(io, i, c, apply_then_close);
        } else {
            return false;
        }
        true
    }

    /// The slot `target` names: an object, or the delete marker that is
    /// its key's current version.
    pub(super) fn find(&self, target: &[u8]) -> Option<usize> {
        if self.object_lock.is_none() {
            return self
                .objects
                .iter()
                .position(|o| o.used && &o.target[..o.target_len] == target);
        }
        self.objects
            .iter()
            .enumerate()
            .filter(|(_, o)| o.used && &o.target[..o.target_len] == target)
            .max_by_key(|(_, o)| o.kept.version)
            .map(|(slot, _)| slot)
    }

    /// The exact slot matching `(target, version)`.
    pub(super) fn find_version(&self, target: &[u8], version: u32) -> Option<usize> {
        self.objects.iter().position(|o| {
            o.used && &o.target[..o.target_len] == target && o.kept.version == version
        })
    }

    /// The slot of the stored object `target` names; not a delete marker.
    pub(super) fn find_live(&self, target: &[u8]) -> Option<usize> {
        self.find(target).filter(|slot| self.objects[*slot].live())
    }

    /// Respond with `status` and the document `doc` as the body.
    fn document<IO: Io>(&mut self, io: &mut IO, i: usize, status: u16, reason: &str, doc: &[u8]) {
        io.buf(self.body_buf(i))[..doc.len()].copy_from_slice(doc);
        self.status(
            io,
            i,
            status,
            reason,
            doc.len() as u64,
            doc.len() as u32,
            false,
        );
    }

    /// Store the request body as the object `c` names, at `found` if it
    /// exists or a delete marker stands for it.
    fn put<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        c: &Conn,
        found: Option<usize>,
        apply_then_close: bool,
    ) {
        let exists = self.find_live(&c.target[..c.target_len]).is_some();
        if exists && c.if_none_match {
            return self.s3_error(io, i, &PRECONDITION_FAILED);
        }
        // Headers that describe it and do not fit are refused, not dropped.
        if c.describing_overflow {
            return self.error_document(io, i, 400, "MetadataTooLarge");
        }
        if c.asked.customer_unusable() {
            return self.s3_error(io, i, &invalid_argument("Requests specifying Server Side Encryption with Customer provided keys must provide a valid encryption algorithm, an appropriate secret key and its MD5."));
        }
        let lock_state = match self.resolve_put_lock(io.unix_secs(), c, true) {
            Ok(lock) => lock,
            Err(e) => return self.s3_error(io, i, &e),
        };
        let slot = if self.object_lock.is_some() {
            self.objects.iter().position(|o| !o.used)
        } else {
            found.or_else(|| self.objects.iter().position(|o| !o.used))
        };
        let Some(slot) = slot else {
            return self.status(io, i, 507, "Insufficient Storage", 0, 0, false);
        };
        let len = c.request_len as usize;
        if self.refuse_checksum(io, i, c) {
            return;
        }
        if !self.sha256_agrees(&c.asked, &io.buf(self.body_buf(i))[..len]) {
            return self.error_document(io, i, 400, "BadDigest");
        }
        let kept = self.keep(&c.asked);
        let o = &mut self.objects[slot];
        o.kept = kept;
        o.lock = lock_state;
        o.checksum = c.claimed.filter(|_| self.cfg.checksum().is_some());
        o.data[..len]
            .copy_from_slice(&io.buf(BufId::new(self.cfg.first_buf() + i as u32 * 2 + 1))[..len]); // body buffer
        o.target[..c.target_len].copy_from_slice(&c.target[..c.target_len]);
        o.target_len = c.target_len;
        o.len = len as u32;
        o.tag = multipart::tag(&o.data[..len]);
        o.data_digest.set(None);
        (o.upload, o.parts) = (0, 0);
        o.used = true;
        o.describing = c.describing;
        o.describing_len = c.describing_len;
        o.untag();
        if apply_then_close {
            return self.close(io, i);
        }
        // A stored part is answered with its tag, and so is an object.
        self.conns[i].reply_tag = Some(self.objects[slot].tag);
        if !c.target[..c.target_len]
            .windows(12)
            .any(|w| w == b"?partNumber=")
        {
            self.conns[i].asked.set_reply(slot as u32);
        }
        self.status(io, i, 200, "OK", 0, 0, false);
    }

    /// Refuse a body whose claimed checksum is wrong, the way a real store
    /// does. Returns whether it was refused.
    pub(super) fn refuse_checksum<IO: Io>(&mut self, io: &mut IO, i: usize, c: &Conn) -> bool {
        let (Some(sum), Some(claimed)) = (self.cfg.checksum(), c.claimed) else {
            return false;
        };
        if sum(&io.buf(self.body_buf(i))[..c.request_len as usize]) == claimed {
            return false;
        }
        // Each store names this error differently; answer as the one whose header was used.
        let doc: &[u8] = if claimed[8..] == [0; 4] {
            b"<?xml version='1.0' encoding='UTF-8'?><Error><Code>CrcMismatch</Code><Message>The CRC32C you specified did not match what we computed.</Message></Error>"
        } else {
            b"<?xml version=\"1.0\"?><Error><Code>BadDigest</Code><Message>checksum mismatch</Message></Error>"
        };
        self.document(io, i, 400, "Bad Request", doc);
        true
    }
}
