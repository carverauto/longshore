// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `GetPart` (`GET /key?part&partNumber=N&uploadId=X`): one part of a
//! multipart upload, or one range of it, while the upload is in progress or
//! after it completed, as Amazon S3 answers it. A part of an upload in
//! progress is the object its `UploadPart` stored; a part of a completed
//! upload is its bytes in the object, whose parts' lengths were kept when it
//! was assembled. Its `ETag` is that of its bytes, as a stored part's is;
//! its CRC-64/NVME is the one it was stored with, in progress only: S3
//! gives none for a part of a completed upload. The parameters stand in
//! any order. An upload is known by its key and id together; one completed
//! from parts not numbered 1 to n serves none (405). `If-Match`,
//! `If-None-Match` and `versionId` are refused (400), as S3 refuses them.

use super::errors::{invalid_argument, S3Error, INVALID_RANGE};
use super::identity::put_decimal;
use super::multipart::{param, part_of, tag, whole_number};
use super::reads::flip;
use super::*;

/// A part of an upload completed from parts not numbered 1 to n.
const UNSUPPORTED: S3Error = S3Error {
    status: 405,
    reason: "Method Not Allowed",
    code: "UnsupportedOperation",
    message: "GetPart is not supported for uploads completed with non-consecutive part numbers",
};

/// The request's names for the upload and its part.
pub(super) struct Asked<'a> {
    /// The key, as the request's path.
    pub(super) path: &'a [u8],
    /// The query: `part`, `partNumber=N` and `uploadId=X`, in any order.
    pub(super) query: &'a [u8],
    /// The upload id as the request wrote it.
    pub(super) id_text: &'a [u8],
    /// The upload the id names, if it is one this server gives.
    pub(super) id: Option<u32>,
}

/// Why a part is not served.
enum Refused {
    /// 404 with this code.
    Missing(&'static str),
    /// 405: the upload was completed from parts not numbered 1 to n.
    Unsupported,
}

/// Where a part's bytes are: in object `slot`, `len` of them from `off`.
struct Found {
    slot: usize,
    off: u32,
    len: u32,
    checksum: Option<[u8; 12]>,
    completed: bool,
}

impl Server {
    /// Answer the `GetPart` that `c` asks.
    pub(super) fn get_part<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        c: &Conn,
        asked: &Asked<'_>,
        behavior: Behavior,
    ) {
        let refused = if c.conditions.has_if_match() {
            Some("if-match header is not supported for this operation.")
        } else if c.conditions.has_if_none_match() {
            Some("if-none-match header is not supported for this operation.")
        } else if param(asked.query, b"versionId").is_some() {
            Some("versionId query parameter is not supported for this operation.")
        } else {
            None
        };
        if let Some(why) = refused {
            return self.s3_error(io, i, &invalid_argument(why));
        }
        let n = param(asked.query, b"partNumber")
            .and_then(whole_number)
            .filter(|n| (1..=10_000).contains(n));
        let Some(n) = n else {
            let why = "Part number must be an integer between 1 and 10000, inclusive";
            return self.s3_error(io, i, &invalid_argument(why));
        };
        match self.find_part(asked, n) {
            Ok(found) => self.serve_part(io, i, c, &found, behavior),
            Err(Refused::Missing(code)) => self.error_document(io, i, 404, code),
            Err(Refused::Unsupported) => self.s3_error(io, i, &UNSUPPORTED),
        }
    }

    /// The part `n` of the upload `asked` names, or why it is refused.
    fn find_part(&self, asked: &Asked<'_>, n: u32) -> Result<Found, Refused> {
        let id = asked.id.ok_or(Refused::Missing("NoSuchUpload"))?;
        if self.upload_entry(id, asked.path).is_some() {
            // Stored by its `UploadPart`, under that request's target.
            let slot = self
                .objects
                .iter()
                .position(|o| part_of(o, asked.path, asked.id_text) == Some(n))
                .ok_or(Refused::Missing("NoSuchPart"))?;
            let o = &self.objects[slot];
            return Ok(Found {
                slot,
                off: 0,
                len: o.len,
                checksum: o.checksum,
                completed: false,
            });
        }
        let slot = self
            .objects
            .iter()
            .position(|o| o.live() && o.upload == id && &o.target[..o.target_len] == asked.path)
            .ok_or(Refused::Missing("NoSuchUpload"))?;
        let o = &self.objects[slot];
        if o.parts == 0 {
            return Err(Refused::Unsupported);
        }
        let k = n as usize - 1;
        if k >= usize::from(o.parts) {
            return Err(Refused::Missing("NoSuchPart"));
        }
        let off: u32 = o.part_lens[..k].iter().sum();
        Ok(Found {
            slot,
            off,
            len: o.part_lens[k],
            checksum: None,
            completed: true,
        })
    }

    /// Serve the part `found`, whole or the range `c` asks of it.
    /// `TruncateBody` sends half of it and `FlipBit` damages one byte.
    fn serve_part<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        c: &Conn,
        found: &Found,
        behavior: Behavior,
    ) {
        let len = found.len;
        let range = match (c.suffix, c.range) {
            (Some(0), _) if len > 0 => return self.s3_error(io, i, &INVALID_RANGE),
            (Some(k), _) if len > 0 => Some((len.saturating_sub(k), len - 1)),
            (None, Some((a, b))) if a <= b && a >= len && len > 0 => {
                return self.s3_error(io, i, &INVALID_RANGE)
            }
            (None, Some((a, b))) if a <= b && len > 0 => Some((a, b.min(len - 1))),
            _ => None,
        };
        let (first, n) = range.map_or((0, len), |(a, b)| (a, b - a + 1));
        if n > self.cfg.buffer_size() {
            return self.status(io, i, 500, "Internal Server Error", 0, 0, false);
        }
        let o = &self.objects[found.slot];
        let from = (found.off + first) as usize;
        let bytes = &o.data[from..from + n as usize];
        io.buf(self.body_buf(i))[..n as usize].copy_from_slice(bytes);
        let part = &o.data[found.off as usize..(found.off + len) as usize];
        let part_tag = tag(part);
        flip(io.buf(self.body_buf(i)), n as usize, behavior);
        let cut = behavior == Behavior::TruncateBody;
        let send = if cut { n / 2 } else { n };
        let (status, reason) = if range.is_some() {
            (206, "Partial Content")
        } else {
            (200, "OK")
        };
        let limit = self.cfg.head_max() as usize;
        let buf = &mut io.buf(self.head_buf(i))[..limit];
        let mut w = HeadWriter::response(buf, status, reason);
        let _: &mut HeadWriter<'_> = w.header_u64("Content-Length", u64::from(n));
        if cut {
            let _: &mut HeadWriter<'_> = w.header("Connection", b"close");
        }
        let _: &mut HeadWriter<'_> = w.header("ETag", &part_tag);
        let state: &[u8] = if found.completed {
            b"COMPLETED"
        } else {
            b"IN_PROGRESS"
        };
        let _: &mut HeadWriter<'_> = w.header("x-amz-multipart-upload-status", state);
        if let Some((a, b)) = range {
            let mut value = [0u8; 48];
            let mut at = 0;
            for (text, v) in [(&b"bytes "[..], a), (b"-", b), (b"/", len)] {
                value[at..at + text.len()].copy_from_slice(text);
                at += text.len();
                at += put_decimal(&mut value[at..], v);
            }
            let _: &mut HeadWriter<'_> = w.header("Content-Range", &value[..at]);
        }
        // Asked for, of a whole part, and a CRC-64/NVME (not a CRC-32C,
        // whose last four bytes are zero).
        let sum = found
            .checksum
            .filter(|sum| c.checksum_mode && range.is_none() && sum[8..] != [0; 4]);
        if let Some(sum) = sum {
            let _: &mut HeadWriter<'_> = w.header("x-amz-checksum-crc64nvme", &sum);
        }
        let mut id = *b"sim-request-0000000000";
        let mut digits = [0u8; 10];
        let d = put_decimal(&mut digits, self.requests as u32);
        id[22 - d..].copy_from_slice(&digits[..d]);
        let _: &mut HeadWriter<'_> = w.header("x-amz-request-id", &id);
        self.charge(&mut w, i);
        let written = w.finish();
        self.send_head(io, i, written.ok(), send, cut);
    }
}
