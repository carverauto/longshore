// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Multipart uploads in the test server.
//!
//! A part is kept in the object table under its whole request target, query
//! included, so it never answers to a plain key. Completion assembles the
//! parts the request lists into one object, which must fit one buffer. A
//! part stored with a CRC-64/NVME must be listed with that checksum, as
//! stricter stores require of an upload that keeps checksums.

use super::*;

/// Uploads in progress at most.
pub(super) const UPLOADS_MAX: usize = 8;
/// A part's tag: sixteen hex digits in quotes.
pub(super) const TAG_LEN: usize = 18;
/// Parts one completion may list.
pub(super) const PARTS_MAX: usize = 32;
const ID_PREFIX: &[u8] = b"sim-upload-";

/// The tag of a part with these bytes: its length and a hash of its content.
pub(super) fn tag(part: &[u8]) -> [u8; TAG_LEN] {
    let mut hash = 0x811c_9dc5u32;
    for b in part {
        hash = (hash ^ u32::from(*b)).wrapping_mul(0x0100_0193);
    }
    let digits = format_hex((part.len() << 32) | hash as usize).0;
    let mut out = [b'"'; TAG_LEN];
    out[1..17].copy_from_slice(&digits);
    out
}

/// The decimal number at the start of `text`.
pub(super) fn number(text: &[u8]) -> Option<u32> {
    let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
    core::str::from_utf8(&text[..digits]).ok()?.parse().ok()
}

/// A hash of the key an upload assembles, kept beside its id.
fn key_hash(path: &[u8]) -> u64 {
    path.iter().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The value of the parameter `name` of `query` (empty if it has none),
/// wherever it stands among the others; `None` if `query` does not name it.
pub(super) fn param<'a>(query: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    query.split(|b| *b == b'&').find_map(|pair| {
        let eq = pair.iter().position(|b| *b == b'=').unwrap_or(pair.len());
        (&pair[..eq] == name).then(|| pair.get(eq + 1..).unwrap_or_default())
    })
}

/// The decimal number that is all of `text`.
pub(super) fn whole_number(text: &[u8]) -> Option<u32> {
    core::str::from_utf8(text).ok()?.parse().ok()
}

/// What follows `name` in `text`, if it occurs.
pub(super) fn after<'a>(text: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let at = text.windows(name.len()).position(|w| w == name)?;
    Some(&text[at + name.len()..])
}

impl Server {
    pub(super) fn error_document<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        status: u16,
        code: &str,
    ) {
        let body = io.buf(self.body_buf(i));
        let mut n = 0;
        for piece in [
            &b"<?xml version=\"1.0\"?><Error><Code>"[..],
            code.as_bytes(),
            b"</Code></Error>",
        ] {
            body[n..n + piece.len()].copy_from_slice(piece);
            n += piece.len();
        }
        self.status(io, i, status, "Error", n as u64, n as u32, false)
    }

    /// Handle the request if it is a multipart one other than storing a
    /// part, which the ordinary PUT path does once the upload is known.
    /// Returns whether the request was answered.
    pub(super) fn multipart<IO: Io>(&mut self, io: &mut IO, i: usize, behavior: Behavior) -> bool {
        let apply_then_close = behavior == Behavior::ApplyThenClose;
        let c = self.conns[i];
        let target = &c.target[..c.target_len];
        let method = &c.method[..c.method_len];
        let Some(split) = target.iter().position(|b| *b == b'?') else {
            return false;
        };
        let (path, query) = (&target[..split], &target[split + 1..]);
        if method == b"POST" && query == b"uploads=" {
            self.begin_upload(io, i, path, apply_then_close);
            return true;
        }
        let Some(id_text) = param(query, b"uploadId") else {
            return false;
        };
        let id = id_text
            .strip_prefix(ID_PREFIX)
            .and_then(|hex| core::str::from_utf8(hex).ok())
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .filter(|id| *id != 0);
        // `part` has no value: `part` as S3's examples write it, `part=`
        // as SigV4 signs it; anywhere in the query.
        if method == b"GET" && param(query, b"part").is_some_and(<[u8]>::is_empty) {
            let part = get_part::Asked {
                path,
                query,
                id_text,
                id,
            };
            self.get_part(io, i, &c, &part, behavior);
            return true;
        }
        let entry = id.and_then(|id| self.upload_entry(id, path));
        let Some(entry) = entry else {
            self.error_document(io, i, 404, "NoSuchUpload");
            return true;
        };
        let upload = Upload {
            path,
            id_text,
            entry,
        };
        match method {
            b"PUT" => false,
            b"DELETE" => {
                self.abort_upload(io, i, &upload, apply_then_close);
                true
            }
            b"POST" => {
                self.complete_upload(io, i, &c, &upload, apply_then_close);
                true
            }
            _ => false,
        }
    }

    /// The entry of the upload in progress `id`, if it assembles `path`:
    /// S3 knows an upload only by its key and id together.
    pub(super) fn upload_entry(&self, id: u32, path: &[u8]) -> Option<usize> {
        let key = key_hash(path);
        (0..UPLOADS_MAX).find(|e| self.uploads[*e] == id && self.upload_keys[*e] == key)
    }

    /// Begin an upload and answer with its id.
    fn begin_upload<IO: Io>(&mut self, io: &mut IO, i: usize, path: &[u8], apply_then_close: bool) {
        let Some(entry) = self.uploads.iter().position(|id| *id == 0) else {
            return self.status(io, i, 507, "Insufficient Storage", 0, 0, false);
        };
        self.uploads_begun += 1;
        self.uploads[entry] = self.uploads_begun;
        self.upload_keys[entry] = key_hash(path);
        if apply_then_close {
            return self.close(io, i);
        }
        let id = format_hex(self.uploads_begun as usize);
        let (key, key_len) = key_text(&self.conns[i]);
        let body = io.buf(self.body_buf(i));
        let mut n = 0;
        for piece in [
            &b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<InitiateMultipartUploadResult><Bucket>bucket</Bucket><Key>"[..],
            &key[..key_len],
            b"</Key><UploadId>",
            ID_PREFIX,
            &id.0[16 - id.1..],
            b"</UploadId></InitiateMultipartUploadResult>",
        ] {
            body[n..n + piece.len()].copy_from_slice(piece);
            n += piece.len();
        }
        self.status(io, i, 200, "OK", n as u64, n as u32, false);
    }

    /// Forget an upload and its parts.
    fn abort_upload<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        upload: &Upload<'_>,
        apply_then_close: bool,
    ) {
        self.end_upload(upload);
        if apply_then_close {
            return self.close(io, i);
        }
        self.status(io, i, 204, "No Content", 0, 0, false);
    }

    /// Free an upload's parts and its entry.
    fn end_upload(&mut self, upload: &Upload<'_>) {
        for o in self.objects.iter_mut() {
            if upload.has_part(o) {
                o.used = false;
            }
        }
        (self.uploads[upload.entry], self.upload_keys[upload.entry]) = (0, 0);
    }

    /// Assemble the parts the request lists into one object.
    fn complete_upload<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        c: &Conn,
        upload: &Upload<'_>,
        apply_then_close: bool,
    ) {
        // Read the list of parts, then assemble them beside it.
        let parsed = listed_parts(&io.buf(self.body_buf(i))[..c.request_len as usize]);
        let (listed, count) = match parsed {
            Ok(parts) => parts,
            Err(code) => return self.error_document(io, i, 400, code),
        };
        let mut assembly = core::mem::take(&mut self.assembly);
        let mut lens = [0u32; PARTS_MAX];
        let assembled = self.assemble(&mut assembly, upload, &listed[..count], &mut lens);
        self.assembly = assembly;
        let total = match assembled {
            Ok(total) => total,
            Err(code) => return self.error_document(io, i, 400, code),
        };
        if count == 0 {
            return self.error_document(io, i, 400, "MalformedXML");
        }
        if let (Some(sum), Some(claimed)) = (self.cfg.checksum(), c.claimed) {
            if sum(&self.assembly[..total]) != claimed {
                return self.error_document(io, i, 400, "BadDigest");
            }
        }
        let id = self.uploads[upload.entry];
        self.end_upload(upload);
        let (tag, slot) = self.store_assembled(upload.path, total, io.unix_secs());
        // Kept for a `GetPart` of the completed upload; of parts not
        // numbered 1 to `count`, none is served (`Object::parts`).
        let consecutive = listed[..count]
            .iter()
            .zip(1..)
            .all(|((n, _, _), k)| *n == k);
        let o = &mut self.objects[slot];
        let parts = if consecutive { count as u8 } else { 0 };
        (o.upload, o.part_lens, o.parts) = (id, lens, parts);
        if self.object_lock.is_some() {
            self.conns[i]
                .asked
                .set_reply_lines(slot as u32, identity::Lines::Version);
        }
        if apply_then_close {
            return self.close(io, i);
        }
        // The object's tag, as S3 gives it: its quotes as references.
        let (key, key_len) = key_text(&self.conns[i]);
        let body = io.buf(self.body_buf(i));
        let mut n = 0;
        for piece in [
            &b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<CompleteMultipartUploadResult><Bucket>bucket</Bucket><Key>"[..],
            &key[..key_len],
            b"</Key><ETag>&quot;",
            &tag[1..TAG_LEN - 1],
            b"&quot;</ETag></CompleteMultipartUploadResult>",
        ] {
            body[n..n + piece.len()].copy_from_slice(piece);
            n += piece.len();
        }
        self.status(io, i, 200, "OK", n as u64, n as u32, false);
    }

    /// Copy the `listed` parts, in order, into `out`. Returns their total
    /// length, or the error code a part is refused with.
    fn assemble(
        &self,
        out: &mut [u8],
        upload: &Upload<'_>,
        listed: &[Listed],
        lens: &mut [u32; PARTS_MAX],
    ) -> Result<usize, &'static str> {
        let mut total = 0usize;
        for (k, (n, claimed_tag, claimed_sum)) in listed.iter().enumerate() {
            let part = self
                .objects
                .iter()
                .find(|o| part_of(o, upload.path, upload.id_text) == Some(*n));
            let part = part
                .filter(|p| p.tag == *claimed_tag)
                .ok_or("InvalidPart")?;
            // A CRC-32C (four zero bytes after it) is never listed.
            let kept = part.checksum.filter(|sum| sum[8..] != [0; 4]);
            if kept.is_some() && claimed_sum.is_none() {
                return Err("InvalidRequest");
            }
            if claimed_sum.is_some() && *claimed_sum != kept {
                return Err("InvalidPart");
            }
            let len = part.len as usize;
            if total + len > out.len() {
                return Err("EntityTooLarge");
            }
            out[total..total + len].copy_from_slice(&part.data[..len]);
            lens[k] = len as u32;
            total += len;
        }
        Ok(total)
    }

    /// Store the `total` assembled bytes as the object `path`: its tag and slot.
    fn store_assembled(&mut self, path: &[u8], total: usize, now: u64) -> ([u8; TAG_LEN], usize) {
        #[expect(
            clippy::expect_used,
            reason = "the object's parts were just freed, so a slot is free"
        )]
        let slot = if self.object_lock.is_some() {
            self.objects.iter().position(|o| !o.used)
        } else {
            self.find(path)
                .or_else(|| self.objects.iter().position(|o| !o.used))
        }
        .expect("the parts just freed leave room");
        let kept = if self.object_lock.is_some() {
            identity::Kept {
                version: self.next_version(),
                ..identity::Kept::default()
            }
        } else {
            Default::default()
        };
        let lock = if self.object_lock.is_some() {
            self.default_lock_state(now)
        } else {
            object_lock::ObjectLockState::default()
        };
        let checksum = self.cfg.checksum().map(|sum| sum(&self.assembly[..total]));
        let o = &mut self.objects[slot];
        o.data[..total].copy_from_slice(&self.assembly[..total]);
        o.target[..path.len()].copy_from_slice(path);
        o.target_len = path.len();
        o.len = total as u32;
        o.tag = tag(&o.data[..total]);
        o.data_digest.set(None);
        o.used = true;
        o.describing_len = 0;
        o.kept = kept;
        o.lock = lock;
        o.untag();
        o.checksum = checksum;
        (o.tag, slot)
    }
}

/// A part a completion lists: its number, its tag and its CRC-64/NVME, if listed.
type Listed = (u32, [u8; TAG_LEN], Option<[u8; 12]>);

/// The upload a request names.
struct Upload<'a> {
    /// The object it assembles.
    path: &'a [u8],
    /// Its id as the request wrote it.
    id_text: &'a [u8],
    /// Its entry in the uploads in progress.
    entry: usize,
}

impl Upload<'_> {
    /// Parts of this upload are the objects whose target ends like this.
    fn has_part(&self, o: &Object) -> bool {
        part_of(o, self.path, self.id_text).is_some()
    }
}

/// The number of the part `o` holds, if it is one of the upload `id_text`
/// to `path`: an object whose target is `path`, then a query naming the
/// upload and the part's number.
pub(super) fn part_of(o: &Object, path: &[u8], id_text: &[u8]) -> Option<u32> {
    let t = &o.target[..o.target_len];
    let query = t.strip_prefix(path)?.strip_prefix(b"?")?;
    if !o.used || param(query, b"uploadId") != Some(id_text) {
        return None;
    }
    param(query, b"partNumber").and_then(whole_number)
}

/// The parts a completion request's body lists, and how many there are, or
/// the error code the list is refused with.
fn listed_parts(body: &[u8]) -> Result<([Listed; PARTS_MAX], usize), &'static str> {
    let mut listed = [(0u32, [0u8; TAG_LEN], None); PARTS_MAX];
    let mut count = 0;
    let mut rest = body;
    while let Some(at) = after(rest, b"<PartNumber>") {
        let (Some(n), Some(tag_at)) = (number(at), after(at, b"<ETag>&quot;")) else {
            return Err("MalformedXML");
        };
        if count == PARTS_MAX || tag_at.len() < 16 {
            return Err("MalformedXML");
        }
        let mut t = [b'"'; TAG_LEN];
        t[1..17].copy_from_slice(&tag_at[..16]);
        let end = after(tag_at, b"</Part>").map_or(0, |e| tag_at.len() - e.len());
        let sum: Option<[u8; 12]> = after(&tag_at[..end], b"<ChecksumCRC64NVME>")
            .and_then(|v| v.get(..12)?.try_into().ok());
        listed[count] = (n, t, sum);
        count += 1;
        rest = tag_at;
    }
    Ok((listed, count))
}

/// The key the request of `c` names, decoded and escaped as XML text,
/// as S3 names it in a document: at most `KEY_TEXT_MAX` bytes of it.
fn key_text(c: &Conn) -> ([u8; KEY_TEXT_MAX], usize) {
    let target = &c.target[..c.target_len];
    let path = target.split(|b| *b == b'?').next().unwrap_or_default();
    let raw = path.strip_prefix(b"/").unwrap_or(path);
    let (mut out, mut n) = ([0u8; KEY_TEXT_MAX], 0);
    let mut put = |bytes: &[u8]| {
        if n + bytes.len() <= KEY_TEXT_MAX {
            out[n..n + bytes.len()].copy_from_slice(bytes);
            n += bytes.len();
        }
    };
    let hex = |b: u8| (b as char).to_digit(16);
    let mut at = 0;
    while at < raw.len() {
        let (byte, used) = match (raw[at], raw.get(at + 1), raw.get(at + 2)) {
            (b'%', Some(&h), Some(&l)) if hex(h).is_some() && hex(l).is_some() => {
                (((hex(h).unwrap_or(0) << 4) | hex(l).unwrap_or(0)) as u8, 3)
            }
            (b, _, _) => (b, 1),
        };
        at += used;
        match byte {
            b'&' => put(b"&amp;"),
            b'<' => put(b"&lt;"),
            b'>' => put(b"&gt;"),
            b'"' => put(b"&quot;"),
            b'\'' => put(b"&apos;"),
            other => put(&[other]),
        }
    }
    (out, n)
}

/// The most bytes of a key a document names.
const KEY_TEXT_MAX: usize = 1024;
