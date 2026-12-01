// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! An object's tags: `PUT`, `GET` and `DELETE` of `/key?tagging`. The
//! `Tagging` document a client puts is kept as it came and given back.

use super::errors::S3Error;
use super::identity::Lines;
use super::object::TAGS_MAX;
use super::*;

/// The document of an object with no tags.
const NO_TAGS: &[u8] =
    b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Tagging><TagSet></TagSet></Tagging>";

impl Server {
    /// Answer a request about the tags of the object at `found`.
    pub(super) fn tagging<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        c: &Conn,
        found: Option<usize>,
        apply_then_close: bool,
    ) {
        let Some(slot) = found.filter(|slot| self.objects[*slot].live()) else {
            return self.no_such_key(io, i);
        };
        if let Some((status, reason)) = self.refused(&c.asked, slot) {
            return self.status(io, i, status, reason, 0, 0, false);
        }
        match &c.method[..c.method_len] {
            b"PUT" => self.put_tags(io, i, c, slot, apply_then_close),
            b"DELETE" => {
                self.objects[slot].untag();
                self.reply_version(i, slot);
                if apply_then_close {
                    return self.close(io, i);
                }
                self.status(io, i, 204, "No Content", 0, 0, false);
            }
            _ => {
                let o = &self.objects[slot];
                let doc = if o.tags_len > 0 {
                    &o.tags[..o.tags_len]
                } else {
                    NO_TAGS
                };
                io.buf(self.body_buf(i))[..doc.len()].copy_from_slice(doc);
                let n = doc.len() as u32;
                self.conns[i].reply_xml = true;
                self.reply_version(i, slot);
                self.status(io, i, 200, "OK", n.into(), n, false);
            }
        }
    }

    /// Keep the `Tagging` document in the request body as the tags of
    /// object `slot`.
    fn put_tags<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        c: &Conn,
        slot: usize,
        apply_then_close: bool,
    ) {
        let len = c.request_len as usize;
        if len > TAGS_MAX {
            return self.s3_error(io, i, &TOO_MANY_TAGS);
        }
        let body = &io.buf(self.body_buf(i))[..len];
        let well_formed = find(body, b"<Tagging").is_some()
            && find(body, b"<TagSet").is_some()
            && body.trim_ascii_end().ends_with(b"</Tagging>");
        if !well_formed {
            return self.s3_error(io, i, &MALFORMED_XML);
        }
        let count = body.windows(5).filter(|w| *w == b"<Tag>").count();
        let o = &mut self.objects[slot];
        o.tags[..len].copy_from_slice(body);
        (o.tags_len, o.tags_count) = (len, count as u16);
        self.reply_version(i, slot);
        if apply_then_close {
            return self.close(io, i);
        }
        self.status(io, i, 200, "OK", 0, 0, false);
    }
}

const TOO_MANY_TAGS: S3Error = S3Error {
    status: 400,
    reason: "Bad Request",
    code: "InvalidTag",
    message: "The TagSet is larger than this store keeps.",
};

const MALFORMED_XML: S3Error = S3Error {
    status: 400,
    reason: "Bad Request",
    code: "MalformedXML",
    message:
        "The XML you provided was not well-formed or did not validate against our published schema",
};

impl Server {
    /// Put the version of object `slot` on the response, as S3 does on
    /// every answer about tags.
    fn reply_version(&mut self, i: usize, slot: usize) {
        self.conns[i]
            .asked
            .set_reply_lines(slot as u32, Lines::Version);
    }
}

/// Where `needle` first occurs in `text`.
fn find(text: &[u8], needle: &[u8]) -> Option<usize> {
    text.windows(needle.len()).position(|w| w == needle)
}
