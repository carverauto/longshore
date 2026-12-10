// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the test server keeps about an object besides its bytes, and the
//! requests that work on objects without carrying one: copy and batch erase.

use super::*;

/// Every object was last modified at the same moment.
pub(super) const LAST_MODIFIED: &[u8] = b"Wed, 21 Oct 2015 07:28:00 GMT";

/// The `name: value` lines kept in a describing block.
pub(super) fn lines(block: &[u8]) -> impl Iterator<Item = (&str, &[u8])> {
    block.split(|b| *b == b'\n').filter_map(|line| {
        let colon = line.iter().position(|b| *b == b':')?;
        let name = core::str::from_utf8(&line[..colon]).ok()?;
        Some((name, line[colon + 1..].trim_ascii()))
    })
}

/// Headers an object keeps from the request that stored it and is served
/// with, as S3 serves them: its content headers, its user metadata, its
/// storage class, its redirect and its object lock.
const KEPT: [&[u8]; 11] = [
    b"cache-control",
    b"content-disposition",
    b"content-encoding",
    b"content-language",
    b"content-type",
    b"expires",
    b"x-amz-object-lock-legal-hold",
    b"x-amz-object-lock-mode",
    b"x-amz-object-lock-retain-until-date",
    b"x-amz-storage-class",
    b"x-amz-website-redirect-location",
];

/// Whether an object keeps a header of this name.
fn describes(name: &[u8], ignore_lock: bool) -> bool {
    if ignore_lock && name.len() >= 18 && name[..18].eq_ignore_ascii_case(b"x-amz-object-lock-") {
        return false;
    }
    let starts = |prefix: &[u8]| {
        name.len() >= prefix.len() && name[..prefix.len()].eq_ignore_ascii_case(prefix)
    };
    starts(b"x-amz-meta-")
        || starts(b"x-goog-meta-")
        || name.eq_ignore_ascii_case(b"x-goog-storage-class")
        || KEPT.iter().any(|k| name.eq_ignore_ascii_case(k))
}

impl Conn {
    /// Keep the headers of a request head that describe the object it
    /// stores, in the order they came. Ones that do not all fit are not
    /// kept in part: the request is marked, and a store refuses it.
    pub(super) fn note_describing(&mut self, head: &[u8], ignore_lock: bool) {
        (self.describing_len, self.describing_overflow) = (0, false);
        for line in head.split(|b| *b == b'\n').skip(1) {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let Some(colon) = line.iter().position(|b| *b == b':') else {
                continue;
            };
            if !describes(&line[..colon], ignore_lock) {
                continue;
            }
            let end = self.describing_len + line.len() + 1;
            if end > DESCRIBING_MAX {
                self.describing_overflow = true;
                continue;
            }
            self.describing[self.describing_len..end - 1].copy_from_slice(line);
            self.describing[end - 1] = b'\n';
            self.describing_len = end;
        }
    }
}

impl Server {
    /// Write the lines that describe object `slot` on a response that
    /// serves it: its tag, date and describing lines, with the request's
    /// `response-*` values in place of the lines they name if `overrides`,
    /// and how many tags it has.
    pub(super) fn describe(&self, w: &mut HeadWriter, i: usize, slot: usize, overrides: bool) {
        let o = &self.objects[slot];
        let _: &mut HeadWriter<'_> = w.header("ETag", &o.tag);
        let _: &mut HeadWriter<'_> = w.header("Last-Modified", LAST_MODIFIED);
        let mut values = [0u8; LIST_TARGET_MAX];
        let asked = if overrides {
            query::overrides(self.conns[i].query_bytes(), &mut values)
        } else {
            [None; query::OVERRIDES.len()]
        };
        let mut written = [false; query::OVERRIDES.len()];
        for (name, value) in lines(&o.describing[..o.describing_len]) {
            let replaced = query::OVERRIDES
                .iter()
                .position(|(_, header)| header.eq_ignore_ascii_case(name))
                .and_then(|k| Some((k, asked[k]?)));
            match replaced {
                Some((k, (at, len))) => {
                    written[k] = true;
                    let header = query::OVERRIDES[k].1;
                    let _: &mut HeadWriter<'_> = w.header(header, &values[at..at + len]);
                }
                None => {
                    let _: &mut HeadWriter<'_> = w.header(name, value);
                }
            }
        }
        for (k, value) in asked.iter().enumerate() {
            if let Some((at, len)) = value.filter(|_| !written[k]) {
                let header = query::OVERRIDES[k].1;
                let _: &mut HeadWriter<'_> = w.header(header, &values[at..at + len]);
            }
        }
        if o.tags_count > 0 {
            let _: &mut HeadWriter<'_> = w.header_u64("x-amz-tagging-count", o.tags_count.into());
        }
    }

    /// Copy the object named by the request's copy source to its target.
    pub(super) fn copy<IO: Io>(&mut self, io: &mut IO, i: usize, apply_then_close: bool) {
        let c = self.conns[i];
        let lock_enabled = self.object_lock.is_some();
        let lock_state = match self.resolve_put_lock(io.unix_secs(), &c, false) {
            Ok(state) => state,
            Err(e) => return self.s3_error(io, i, &e),
        };
        let source = &c.copy_source[..c.copy_source_len];
        // "/bucket/key": the object table knows the key as "/key".
        let key_at = source
            .iter()
            .skip(1)
            .position(|b| *b == b'/')
            .map_or(source.len(), |at| at + 1);
        let Some(from) = self.copy_source_slot(&source[key_at..]) else {
            return self.error_document(io, i, 404, "NoSuchKey");
        };
        let to = if lock_enabled {
            self.objects.iter().position(|o| !o.used)
        } else {
            self.objects
                .iter()
                .position(|o| o.used && o.target[..o.target_len] == c.target[..c.target_len])
                .or_else(|| self.objects.iter().position(|o| !o.used))
        };
        let Some(to) = to else {
            return self.status(io, i, 507, "Insufficient Storage", 0, 0, false);
        };
        // With `REPLACE`, the copy is described by the request, not by its source.
        let replace = c.metadata_replace;
        if replace && c.describing_overflow {
            return self.error_document(io, i, 400, "MetadataTooLarge");
        }
        if to == from && replace {
            let o = &mut self.objects[to];
            (o.describing, o.describing_len) = (c.describing, c.describing_len);
        }
        if to != from {
            self.copy_slot(io, i, &c, from, to, replace);
        }
        if lock_enabled {
            self.objects[to].kept = self.keep(&c.asked);
            self.objects[to].lock = lock_state;
            self.conns[i]
                .asked
                .set_reply_lines(to as u32, identity::Lines::Version);
        }
        if apply_then_close {
            return self.close(io, i);
        }
        let doc = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<CopyObjectResult><ETag>&quot;copied&quot;</ETag></CopyObjectResult>";
        io.buf(self.body_buf(i))[..doc.len()].copy_from_slice(doc);
        self.status(io, i, 200, "OK", doc.len() as u64, doc.len() as u32, false)
    }

    fn copy_source_slot(&self, rel: &[u8]) -> Option<usize> {
        if self.object_lock.is_none() {
            return self
                .objects
                .iter()
                .position(|o| o.live() && &o.target[..o.target_len] == rel);
        }
        if let Some(q) = rel.iter().position(|b| *b == b'?') {
            if let Some(v_raw) = multipart::param(&rel[q + 1..], b"versionId") {
                let v = core::str::from_utf8(v_raw)
                    .ok()
                    .and_then(|s| s.strip_prefix("sim-v")?.parse().ok())
                    .unwrap_or(u32::MAX);
                return self
                    .find_version(&rel[..q], v)
                    .filter(|slot| self.objects[*slot].live());
            }
        }
        self.find_live(rel)
    }

    fn copy_slot<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        c: &Conn,
        from: usize,
        to: usize,
        replace: bool,
    ) {
        let src = &self.objects[from];
        let (len, checksum, tag) = (src.len, src.checksum, src.tag);
        let (describing, describing_len) = if replace {
            (c.describing, c.describing_len)
        } else {
            (src.describing, src.describing_len)
        };
        let (tags, tags_len, tags_count) = (src.tags, src.tags_len, src.tags_count);
        let scratch = BufId::new(self.cfg.first_buf() + i as u32 * 2 + 1);
        io.buf(scratch)[..len as usize].copy_from_slice(&src.data[..len as usize]);
        let o = &mut self.objects[to];
        o.data[..len as usize].copy_from_slice(&io.buf(scratch)[..len as usize]);
        o.target[..c.target_len].copy_from_slice(&c.target[..c.target_len]);
        o.target_len = c.target_len;
        (o.len, o.checksum, o.tag, o.used) = (len, checksum, tag, true);
        o.data_digest.set(None);
        (o.upload, o.parts) = (0, 0);
        (o.describing, o.describing_len) = (describing, describing_len);
        (o.tags, o.tags_len, o.tags_count) = (tags, tags_len, tags_count);
        o.kept = Default::default();
        o.lock = object_lock::ObjectLockState::default();
    }
}
