// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Reading what a parsed request head asks for into its connection.

use super::*;

/// The account that owns the bucket, as `x-amz-expected-bucket-owner` names it.
const BUCKET_OWNER: &[u8] = b"111122223333";

/// Judges a request by its method, its target exactly as sent, the bytes of
/// its head and the parsed fields. Called while requests run, so it must
/// not allocate.
pub type VerifyFn = fn(method: &[u8], target: &[u8], head: &[u8], fields: &Fields) -> bool;

impl Server {
    /// Record on connection `i` what the request head in `buf` asks for.
    /// Returns whether its method or target is too long to keep.
    pub(super) fn note_request(&mut self, i: usize, buf: &[u8], head: &RequestHead) -> bool {
        let method = head.method(buf);
        let target = in_bucket(head.target(buf), self.bucket.as_bytes());
        let authorized = self.authorizes(buf, head);
        let ignore_lock_describing = self.object_lock.is_some();
        let c = &mut self.conns[i];
        let too_long = c.note_target(buf, head.fields(), method, target);
        c.note_fields(buf, head.fields(), ignore_lock_describing);
        c.authorized = authorized;
        too_long
    }

    /// Whether the request is allowed: its access key is on the list, if
    /// there is one, the test's check accepts it, and it carries the
    /// session token, if one is required.
    fn authorizes(&self, buf: &[u8], head: &RequestHead) -> bool {
        let (allowed_keys, allowed_count) = (&self.allowed_keys, self.allowed_count);
        let mut authorized = allowed_count == 0
            || head.fields().header(buf, "authorization").is_some_and(|v| {
                // "... Credential=<access key>/<date>/...", or "Bearer <token>".
                let key = v.strip_prefix(b"Bearer ").or_else(|| {
                    v.windows(11)
                        .position(|w| w == b"Credential=")
                        .map(|at| &v[at + 11..])
                        .and_then(|rest| rest.split(|b| *b == b'/').next())
                });
                key.is_some_and(|k| {
                    allowed_keys[..allowed_count]
                        .iter()
                        .any(|(a, n)| &a[..*n] == k)
                })
            });
        if let Some(verify) = self.verify {
            authorized &= verify(
                head.method(buf),
                head.target(buf),
                &buf[..head.fields().head_len()],
                head.fields(),
            );
        }
        let (token, token_len) = self.session_token;
        if token_len > 0 {
            authorized &=
                head.fields().header(buf, "x-amz-security-token") == Some(&token[..token_len]);
        }
        authorized
    }
}

/// With the bucket in the path, "/bucket/rest" is served as "/rest".
fn in_bucket<'a>(target: &'a [u8], bucket: &[u8]) -> &'a [u8] {
    target
        .strip_prefix(b"/")
        .and_then(|t| t.strip_prefix(bucket))
        .filter(|rest| !bucket.is_empty() && rest.first() == Some(&b'/'))
        .unwrap_or(target)
}

impl Conn {
    /// Keep the method and target, and what the target and identity headers
    /// ask about the object. Returns whether either is too long to keep.
    ///
    /// An object query, `/key?params` with every parameter one S3 serves
    /// on the object, is kept after the path, and the object table knows
    /// the path alone.
    fn note_target(&mut self, buf: &[u8], fields: &Fields, method: &[u8], target: &[u8]) -> bool {
        let object_query = target
            .iter()
            .position(|b| *b == b'?')
            .filter(|at| *at > 1)
            .and_then(|at| Some((at, query::ObjectQuery::read(method, &target[at + 1..])?)));
        let (path_len, mut query) =
            object_query.unwrap_or((target.len(), query::ObjectQuery::NONE));
        let target_max = if method == b"GET" && target.starts_with(b"/?") {
            LIST_TARGET_MAX
        } else {
            TARGET_MAX
        };
        // The query is read again only for its `response-*` values. One
        // without them may be longer than the room, as a version id of a
        // thousand bytes makes it.
        let target = if target.len() > LIST_TARGET_MAX && !query.overrides {
            query.len = 0;
            &target[..path_len]
        } else {
            target
        };
        let too_long = path_len > target_max
            || target.len() > LIST_TARGET_MAX
            || method.len() > self.method.len();
        self.asked = identity::Asked::read(|name| fields.header(buf, name));
        self.asked.version = query.version;
        self.query = query;
        self.conditions = conditions::Conditions::read(|name| fields.header(buf, name));
        if !too_long {
            self.target[..target.len()].copy_from_slice(target);
            self.target_len = path_len;
            self.method[..method.len()].copy_from_slice(method);
            self.method_len = method.len();
        }
        too_long
    }

    /// Keep what the request's other headers ask for, and forget what the
    /// last response carried.
    fn note_fields(&mut self, buf: &[u8], fields: &Fields, ignore_lock_describing: bool) {
        self.close_after = fields.close();
        self.if_none_match = fields.header(buf, "if-none-match") == Some(b"*")
            || fields.header(buf, "x-goog-if-generation-match") == Some(b"0");
        self.claimed = claimed_checksum(buf, fields);
        self.reply_checksum = None;
        self.reply_tag = None;
        self.reply_object = None;
        let head = &buf[..fields.head_len()];
        self.note_describing(head, ignore_lock_describing);
        self.has_integrity_header = has_integrity_header(head);
        self.bypass_governance = fields
            .header(buf, "x-amz-bypass-governance-retention")
            .is_some_and(|v| v.eq_ignore_ascii_case(b"true"));
        self.lock_headers = object_lock::LockHeaders::read(|name| fields.header(buf, name));
        self.metadata_replace = fields
            .header(buf, "x-amz-metadata-directive")
            .is_some_and(|v| v.eq_ignore_ascii_case(b"REPLACE"));
        let source = fields
            .header(buf, "x-amz-copy-source")
            .or_else(|| fields.header(buf, "x-goog-copy-source"))
            .filter(|v| v.len() <= TARGET_MAX)
            .unwrap_or(b"");
        self.copy_source[..source.len()].copy_from_slice(source);
        self.copy_source_len = source.len();
        self.checksum_mode = fields.header(buf, "x-amz-checksum-mode") == Some(b"ENABLED");
        self.bearer = fields
            .header(buf, "authorization")
            .is_some_and(|v| v.starts_with(b"Bearer "));
        self.request_payer = fields
            .header(buf, "x-amz-request-payer")
            .is_some_and(|v| v.eq_ignore_ascii_case(b"requester"));
        self.owner_refused = fields
            .header(buf, "x-amz-expected-bucket-owner")
            .is_some_and(|v| v != BUCKET_OWNER);
        self.reply_xml = false;
        self.reply_overrides = false;
        self.range_sent = fields.header(buf, "range").is_some();
        let spec = fields.header(buf, "range").and_then(|v| {
            let v = core::str::from_utf8(v).ok()?.strip_prefix("bytes=")?;
            v.split_once('-')
        });
        // `a-b`, `a-` to the end, and `-n`, the last bytes, as S3 reads them.
        (self.range, self.suffix) = match spec {
            Some(("", n)) => (None, n.parse().ok()),
            Some((a, "")) => (a.parse().ok().map(|a| (a, u32::MAX)), None),
            Some((a, b)) => (a.parse().ok().zip(b.parse().ok()), None),
            None => (None, None),
        };
    }
}

/// Whether the request head carries a `Content-MD5` or `x-amz-checksum-*`
/// payload integrity header (other than `algorithm`, `mode`, or `type`).
fn has_integrity_header(head: &[u8]) -> bool {
    for line in head.split(|b| *b == b'\n').skip(1) {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(colon) = line.iter().position(|b| *b == b':') else {
            continue;
        };
        let name = &line[..colon];
        let value = line[colon + 1..].trim_ascii();
        if value.is_empty() {
            continue;
        }
        if name.eq_ignore_ascii_case(b"content-md5") {
            return true;
        }
        if name.len() > 15
            && name[..15].eq_ignore_ascii_case(b"x-amz-checksum-")
            && !name.eq_ignore_ascii_case(b"x-amz-checksum-algorithm")
            && !name.eq_ignore_ascii_case(b"x-amz-checksum-mode")
            && !name.eq_ignore_ascii_case(b"x-amz-checksum-type")
        {
            return true;
        }
    }
    false
}

/// The checksum the request claims for its body: S3's CRC-64/NVME as sent,
/// or Google Cloud Storage's CRC-32C followed by four zero bytes.
fn claimed_checksum(buf: &[u8], fields: &Fields) -> Option<[u8; 12]> {
    fields
        .header(buf, "x-amz-checksum-crc64nvme")
        .and_then(|v| v.try_into().ok())
        .or_else(|| {
            let v = fields
                .header(buf, "x-goog-hash")?
                .strip_prefix(b"crc32c=")?;
            let mut sum = [0u8; 12];
            sum[..8].copy_from_slice(v.get(..8).filter(|_| v.len() == 8)?);
            Some(sum)
        })
}
