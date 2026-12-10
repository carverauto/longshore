// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Deleting an object: on its condition, and with versions kept, by
//! leaving a delete marker as its key's current version, plus batch erase.

use super::errors::{ACCESS_DENIED, PRECONDITION_FAILED};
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
        if self.object_lock.is_some() {
            if !self.delete_locked(io, i, c, found) {
                return;
            }
        } else {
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
        }
        if apply_then_close {
            return self.close(io, i);
        }
        self.status(io, i, 204, "No Content", 0, 0, false);
    }

    fn delete_locked<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        c: &Conn,
        found: Option<usize>,
    ) -> bool {
        if c.asked.version != 0 {
            if let Some(slot) = found {
                if !self.objects[slot].kept.marker
                    && !self.can_delete(slot, io.unix_secs(), c.bypass_governance)
                {
                    self.s3_error(io, i, &ACCESS_DENIED);
                    return false;
                }
                self.conns[i]
                    .asked
                    .set_reply_lines(slot as u32, Lines::Version);
                self.objects[slot].used = false;
            }
            return true;
        }
        let Some(slot) = self.objects.iter().position(|o| !o.used) else {
            self.status(io, i, 507, "Insufficient Storage", 0, 0, false);
            return false;
        };
        let version = self.next_version();
        let o = &mut self.objects[slot];
        o.target[..c.target_len].copy_from_slice(&c.target[..c.target_len]);
        (o.target_len, o.len, o.used) = (c.target_len, 0, true);
        (o.checksum, o.describing_len, o.upload, o.parts) = (None, 0, 0, 0);
        o.data_digest.set(None);
        o.untag();
        o.kept = Kept {
            version,
            marker: true,
            ..Kept::default()
        };
        o.lock = object_lock::ObjectLockState::default();
        self.conns[i]
            .asked
            .set_reply_lines(slot as u32, Lines::Version);
        true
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

    /// Erase the keys the request body names and report the ones refused.
    ///
    /// With Object Lock enabled, more than 8 refusals fail closed with
    /// `500 InternalError` (entries parsed earlier in the body have already
    /// been applied).
    pub(super) fn erase_many<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let c = self.conns[i];
        let len = c.request_len as usize;
        if let (Some(sum), Some(claimed)) = (self.cfg.checksum(), c.claimed) {
            if sum(&io.buf(self.body_buf(i))[..len]) != claimed {
                return self.error_document(io, i, 400, "BadDigest");
            }
        }
        let now = io.unix_secs();
        let lock_enabled = self.object_lock.is_some();
        let mut refused = [RefusedEntry::EMPTY; 8];
        let mut refused_count = 0usize;
        {
            let body = &io.buf(self.body_buf(i))[..len];
            let mut rest = body;
            while let Some(parsed) = parse_delete_entry(rest, lock_enabled) {
                let Ok((entry, next)) = parsed else {
                    return self.error_document(io, i, 400, "MalformedXML");
                };
                if !self.apply_delete_entry(now, &c, &entry) {
                    if refused_count < refused.len() {
                        refused[refused_count] = RefusedEntry::from_entry(&entry);
                        refused_count += 1;
                    } else if lock_enabled {
                        return self.error_document(io, i, 500, "InternalError");
                    }
                }
                rest = next;
            }
        }
        let Some(n) = write_delete_result(io.buf(self.body_buf(i)), &refused[..refused_count])
        else {
            return self.error_document(io, i, 500, "InternalError");
        };
        self.status(io, i, 200, "OK", n as u64, n as u32, false)
    }

    fn apply_delete_entry(&mut self, now: u64, c: &Conn, entry: &DeleteEntry) -> bool {
        let key = &entry.key[..entry.key_len];
        let denied = self.erase_denied.as_bytes();
        if !denied.is_empty() && key.starts_with(denied) {
            return false;
        }
        if self.object_lock.is_some() {
            if let Some(version_id) = entry.version_id {
                for slot in 0..self.objects.len() {
                    let o = &self.objects[slot];
                    if !o.used || o.kept.version != version_id {
                        continue;
                    }
                    let mut decoded = [0u8; TARGET_MAX];
                    let n = percent_decode(&o.target[1..o.target_len], &mut decoded);
                    if &decoded[..n] == key {
                        if !o.kept.marker && !self.can_delete(slot, now, c.bypass_governance) {
                            return false;
                        }
                        self.objects[slot].used = false;
                        return true;
                    }
                }
                return true;
            }
            return self.insert_batch_delete_marker(key);
        }
        for o in self.objects.iter_mut().filter(|o| o.live()) {
            let mut decoded = [0u8; TARGET_MAX];
            let n = percent_decode(&o.target[1..o.target_len], &mut decoded);
            if &decoded[..n] == key {
                o.used = false;
            }
        }
        true
    }

    fn insert_batch_delete_marker(&mut self, key: &[u8]) -> bool {
        let Some(slot) = self.objects.iter().position(|o| !o.used) else {
            return false;
        };
        let mut target = [0u8; TARGET_MAX];
        let mut target_len = 0usize;
        for o in &self.objects {
            if o.used {
                let mut decoded = [0u8; TARGET_MAX];
                let n = percent_decode(&o.target[1..o.target_len], &mut decoded);
                if &decoded[..n] == key {
                    target[..o.target_len].copy_from_slice(&o.target[..o.target_len]);
                    target_len = o.target_len;
                    break;
                }
            }
        }
        if target_len == 0 {
            target[0] = b'/';
            let Some(enc_len) = encode_key(key, &mut target[1..]) else {
                return false;
            };
            target_len = 1 + enc_len;
        }
        let version = self.next_version();
        let o = &mut self.objects[slot];
        o.target[..target_len].copy_from_slice(&target[..target_len]);
        (o.target_len, o.len, o.used) = (target_len, 0, true);
        (o.checksum, o.describing_len, o.upload, o.parts) = (None, 0, 0, 0);
        o.data_digest.set(None);
        o.untag();
        o.kept = Kept {
            version,
            marker: true,
            ..Kept::default()
        };
        o.lock = object_lock::ObjectLockState::default();
        true
    }
}

#[derive(Clone, Copy)]
struct DeleteEntry {
    key: [u8; TARGET_MAX],
    key_len: usize,
    version_raw: [u8; 64],
    version_len: usize,
    version_id: Option<u32>,
}

impl DeleteEntry {
    const EMPTY: Self = Self {
        key: [0; TARGET_MAX],
        key_len: 0,
        version_raw: [0; 64],
        version_len: 0,
        version_id: None,
    };
}

#[derive(Clone, Copy)]
struct RefusedEntry {
    key: [u8; TARGET_MAX],
    key_len: usize,
    version_raw: [u8; 64],
    version_len: usize,
}

impl RefusedEntry {
    const EMPTY: Self = Self {
        key: [0; TARGET_MAX],
        key_len: 0,
        version_raw: [0; 64],
        version_len: 0,
    };

    fn from_entry(e: &DeleteEntry) -> Self {
        Self {
            key: e.key,
            key_len: e.key_len,
            version_raw: e.version_raw,
            version_len: e.version_len,
        }
    }
}

fn encode_key(input: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut n = 0;
    for &b in input {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            *out.get_mut(n)? = b;
            n += 1;
        } else {
            let dst = out.get_mut(n..n + 3)?;
            dst[0] = b'%';
            dst[1] = b"0123456789ABCDEF"[(b >> 4) as usize];
            dst[2] = b"0123456789ABCDEF"[(b & 15) as usize];
            n += 3;
        }
    }
    Some(n)
}

fn parse_delete_entry(rest: &[u8], lock_enabled: bool) -> Option<Result<(DeleteEntry, &[u8]), ()>> {
    if !lock_enabled {
        let at = rest.windows(5).position(|w| w == b"<Key>")?;
        let text = &rest[at + 5..];
        let Some(end) = text.windows(6).position(|w| w == b"</Key>") else {
            return Some(Err(()));
        };
        let mut entry = DeleteEntry::EMPTY;
        let Some(key_len) = super::xml::unescape(&text[..end], &mut entry.key) else {
            return Some(Err(()));
        };
        entry.key_len = key_len;
        return Some(Ok((entry, &text[end + 6..])));
    }
    let (scope, next) = if let Some(obj_at) = rest.windows(8).position(|w| w == b"<Object>") {
        let after = &rest[obj_at + 8..];
        let Some(obj_end) = after.windows(9).position(|w| w == b"</Object>") else {
            return Some(Err(()));
        };
        (&after[..obj_end], &after[obj_end + 9..])
    } else {
        let at = rest.windows(5).position(|w| w == b"<Key>")?;
        let text = &rest[at + 5..];
        let Some(end) = text.windows(6).position(|w| w == b"</Key>") else {
            return Some(Err(()));
        };
        return Some(
            parse_entry_fields(&rest[at..at + 5 + end + 6]).map(|e| (e, &text[end + 6..])),
        );
    };
    Some(parse_entry_fields(scope).map(|e| (e, next)))
}

fn parse_entry_fields(scope: &[u8]) -> Result<DeleteEntry, ()> {
    let mut entry = DeleteEntry::EMPTY;
    let at = scope.windows(5).position(|w| w == b"<Key>").ok_or(())?;
    let text = &scope[at + 5..];
    let end = text.windows(6).position(|w| w == b"</Key>").ok_or(())?;
    entry.key_len = super::xml::unescape(&text[..end], &mut entry.key).ok_or(())?;
    if let Some(v_at) = scope.windows(11).position(|w| w == b"<VersionId>") {
        let v_text = &scope[v_at + 11..];
        let v_end = v_text
            .windows(12)
            .position(|w| w == b"</VersionId>")
            .ok_or(())?;
        let v_len = super::xml::unescape(&v_text[..v_end], &mut entry.version_raw).ok_or(())?;
        entry.version_len = v_len;
        let v_num = core::str::from_utf8(&entry.version_raw[..v_len])
            .ok()
            .and_then(|s| s.strip_prefix("sim-v")?.parse().ok())
            .unwrap_or(u32::MAX);
        entry.version_id = Some(v_num);
    }
    Ok(entry)
}

fn write_delete_result(body: &mut [u8], refused: &[RefusedEntry]) -> Option<usize> {
    let mut n = 0;
    let put = |dst: &mut [u8], pos: &mut usize, bytes: &[u8]| -> Option<()> {
        dst.get_mut(*pos..*pos + bytes.len())?
            .copy_from_slice(bytes);
        *pos += bytes.len();
        Some(())
    };
    let put_escaped = |dst: &mut [u8], pos: &mut usize, raw: &[u8]| -> Option<()> {
        for b in raw {
            match super::xml::reference(*b) {
                Some(escaped) => put(dst, pos, escaped)?,
                None => put(dst, pos, &[*b])?,
            }
        }
        Some(())
    };
    put(
        body,
        &mut n,
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<DeleteResult>",
    )?;
    for r in refused {
        put(body, &mut n, b"<Error><Key>")?;
        put_escaped(body, &mut n, &r.key[..r.key_len])?;
        put(body, &mut n, b"</Key>")?;
        if r.version_len > 0 {
            put(body, &mut n, b"<VersionId>")?;
            put_escaped(body, &mut n, &r.version_raw[..r.version_len])?;
            put(body, &mut n, b"</VersionId>")?;
        }
        put(
            body,
            &mut n,
            b"<Code>AccessDenied</Code><Message>Access Denied</Message></Error>",
        )?;
    }
    put(body, &mut n, b"</DeleteResult>")?;
    Some(n)
}
