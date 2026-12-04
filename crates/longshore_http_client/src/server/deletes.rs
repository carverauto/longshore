// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Deleting an object: on its condition, and with versions kept, by
//! leaving a delete marker as its key's current version.

use super::errors::PRECONDITION_FAILED;
use super::identity::{Kept, Lines};
use super::*;

impl Server {
    /// Delete the object at `found`.
    pub(super) fn delete<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        c: &Conn,
        found: Option<usize>,
        apply_then_close: bool,
    ) {
        if c.conditions.has_if_match() {
            let live = found.filter(|slot| self.objects[*slot].live());
            let Some(slot) = live else {
                return self.no_such_key(io, i);
            };
            if !c.conditions.if_match_holds(&self.objects[slot].tag) {
                return self.s3_error(io, i, &PRECONDITION_FAILED);
            }
        }
        match found {
            Some(slot) if self.versions.is_some() => self.delete_version(i, c, slot),
            Some(slot) => self.objects[slot].used = false,
            // Google Cloud Storage refuses to delete what is not there; S3 does not.
            None if c.bearer => {
                let doc = b"<?xml version='1.0' encoding='UTF-8'?><Error><Code>NoSuchKey</Code><Message>The specified key does not exist.</Message></Error>";
                io.buf(self.body_buf(i))[..doc.len()].copy_from_slice(doc);
                let n = doc.len() as u32;
                return self.status(io, i, 404, "Not Found", n.into(), n, false);
            }
            None => {}
        }
        if apply_then_close {
            return self.close(io, i);
        }
        self.status(io, i, 204, "No Content", 0, 0, false);
    }

    /// With versions kept, delete what is at `slot` as S3 does: the
    /// version the request names goes for good, and an object with none
    /// named gives way to a delete marker with a version of its own.
    fn delete_version(&mut self, i: usize, c: &Conn, slot: usize) {
        let kept = self.objects[slot].kept;
        if c.asked.version != 0 {
            if c.asked.version == kept.version {
                self.conns[i]
                    .asked
                    .set_reply_lines(slot as u32, Lines::Version);
                self.objects[slot].used = false;
            }
            return;
        }
        if kept.marker {
            return;
        }
        let version = self.next_version();
        let o = &mut self.objects[slot];
        o.kept = Kept {
            version,
            marker: true,
            ..Kept::default()
        };
        (o.len, o.checksum, o.describing_len, o.upload) = (0, None, 0, 0);
        o.untag();
        self.conns[i]
            .asked
            .set_reply_lines(slot as u32, Lines::Version);
    }
}
