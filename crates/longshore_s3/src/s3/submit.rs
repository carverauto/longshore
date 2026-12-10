// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Starting operations: one slot per store, fetch, list or erase.

use super::*;

/// Where a listing starts.
#[derive(Clone, Copy)]
pub(super) enum ListFrom<'a> {
    Start,
    /// After this key, in key order.
    After(&'a str),
    /// Where the listing that returned this continuation token stopped.
    Token(&'a str),
}

impl S3 {
    /// Take a slot and fill it in, without sending anything yet.
    #[expect(
        clippy::too_many_arguments,
        reason = "fills a request slot from the parts every request method passes through; each argument is one of those parts"
    )]
    pub(super) fn prepare<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        kind: Kind,
        body: Option<(BufId, u32)>,
        response_buf: Option<BufId>,
        checksum: Checksum,
        query: &[u8],
        to: Option<(SocketAddr, u16)>,
    ) -> Result<usize, SubmitError> {
        let i = self.slots[..self.cfg.requests_max as usize]
            .iter()
            .position(|s| s.state == State::Free)
            .ok_or(SubmitError::Busy)?;
        let root = self.root.as_bytes();
        self.options[i].clear();
        let s = &mut self.slots[i];
        (s.to, s.cancelled, s.sent) = (to, false, false);
        s.candidate = false;
        s.comparing = false;
        s.attempts_max = self.cfg.attempts_max;
        s.stream = None;
        (s.sha256, s.exact) = (None, None);
        // Only a request sent on as it came, or bucket-level Object Lock
        // configuration, may be of the bucket itself.
        if key.is_empty()
            && !matches!(
                kind,
                Kind::Forward { .. }
                    | Kind::GetObjectLockConfiguration
                    | Kind::PutObjectLockConfiguration
            )
        {
            return Err(SubmitError::BadKey);
        }
        let at = root.len();
        s.path[..at].copy_from_slice(root);
        s.path[at] = b'/';
        let key_room = &mut s.path[at + 1..at + 1 + KEY_ENCODED_MAX - 1];
        s.path_len =
            at + 1 + uri_encode(key.as_bytes(), false, key_room).ok_or(SubmitError::BadKey)?;
        s.query[..query.len()].copy_from_slice(query);
        s.query_len = query.len();
        s.token = token;
        s.kind = kind;
        s.body = body;
        s.response_buf = response_buf;
        s.attempts = 0;
        s.address_waits = 0;
        s.delays = 0;
        if let Checksum::Sha256(digest) = checksum {
            if self.cfg.vendor != Vendor::S3 || !matches!(kind, Kind::Store { .. }) {
                return Err(SubmitError::Unsupported);
            }
            s.sha256 = Some(digest);
        }
        let crc_body = kind.stores_bytes()
            || matches!(
                kind,
                Kind::PutObjectLockConfiguration
                    | Kind::PutObjectRetention { .. }
                    | Kind::PutObjectLegalHold
            );
        s.crc = match (checksum, body) {
            (Checksum::Provided(crc), _) => Some(crc),
            (Checksum::Compute, Some((buf, len))) if crc_body => Some(match self.cfg.vendor {
                Vendor::S3 => longshore_crc::crc64_nvme(&io.buf(buf)[..len as usize]),
                Vendor::Gcs => u64::from(longshore_crc::crc32c(&io.buf(buf)[..len as usize])),
            }),
            _ => None,
        };
        Ok(i)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "`prepare` followed by the first attempt, so it takes exactly `prepare`'s arguments"
    )]
    pub(super) fn submit<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        kind: Kind,
        body: Option<(BufId, u32)>,
        response_buf: Option<BufId>,
        checksum: Checksum,
        query: &[u8],
        to: Option<(SocketAddr, u16)>,
    ) -> Result<(), SubmitError> {
        let i = self.prepare(
            io,
            token,
            key,
            kind,
            body,
            response_buf,
            checksum,
            query,
            to,
        )?;
        self.attempt(io, i);
        Ok(())
    }

    /// Send `options` with the operation in slot `i`. An `x-amz-checksum-*`
    /// value among them replaces the one the slot would send: it sends none
    /// of its own, and so has none to compare a stored object's with.
    /// `Content-MD5` replaces nothing: the slot keeps its CRC for retries
    /// and comparisons (a batch erase or Object Lock XML put only leaves
    /// its header off, in `s3_signed`).
    pub(super) fn give_options(&mut self, i: usize, options: &Options) {
        self.options[i].assign(options);
        if options.is_once() {
            self.slots[i].attempts_max = 1;
        }
        if options.carries_amz_checksum() {
            (self.slots[i].crc, self.slots[i].sha256) = (None, None);
        }
    }

    /// Store `len` bytes of `body` at `key`, replacing any existing object.
    pub fn store<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        body: BufId,
        len: u32,
        checksum: Checksum,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        self.submit(
            io,
            token,
            key,
            Kind::Store { no_clobber: false },
            Some((body, len)),
            None,
            checksum,
            b"",
            to,
        )
    }

    /// Store only if no object exists at `key`.
    pub fn store_no_clobber<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        body: BufId,
        len: u32,
        checksum: Checksum,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        self.submit(
            io,
            token,
            key,
            Kind::Store { no_clobber: true },
            Some((body, len)),
            None,
            checksum,
            b"",
            to,
        )
    }

    /// Fetch the object, or the inclusive byte `range` of it, into `into`.
    pub fn fetch<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        range: Option<(u64, u64)>,
        into: BufId,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        if range.is_some_and(|(first, last)| first > last) {
            return Err(SubmitError::BadRange);
        }
        self.submit(
            io,
            token,
            key,
            Kind::Fetch { range },
            None,
            Some(into),
            Checksum::None,
            b"",
            to,
        )
    }

    /// List up to `max_keys` keys that start with `prefix` and sort after
    /// `start_after`, into `into`. To page, pass the last key of the previous
    /// page as `start_after` while the listing reports `is_truncated`.
    pub fn list<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        prefix: &str,
        start_after: Option<&str>,
        max_keys: u16,
        into: BufId,
    ) -> Result<(), SubmitError> {
        self.list_with(io, token, prefix, start_after, max_keys, None, into)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "selects a caller slot and builds the listing query shared by the public list methods"
    )]
    pub(super) fn submit_list<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        prefix: &str,
        from: ListFrom<'_>,
        max_keys: u16,
        delimiter: Option<&str>,
        into: BufId,
        to: Option<(SocketAddr, u16)>,
    ) -> Result<(), SubmitError> {
        let i = self.slots[..self.cfg.requests_max as usize]
            .iter()
            .position(|s| s.state == State::Free)
            .ok_or(SubmitError::Busy)?;
        self.list_in_slot(
            io, i, token, prefix, from, max_keys, delimiter, into, to, false,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "builds the listing query that the list methods share; each argument is one part of that query or the slot it goes in"
    )]
    pub(super) fn list_in_slot<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        token: u64,
        prefix: &str,
        from: ListFrom,
        max_keys: u16,
        delimiter: Option<&str>,
        into: BufId,
        to: Option<(SocketAddr, u16)>,
        candidate: bool,
    ) -> Result<(), SubmitError> {
        // The query is stored already encoded and in the sorted order
        // signing requires: continuation-token, delimiter, list-type,
        // max-keys, prefix, start-after.
        let root = self.root.as_bytes();
        self.options[i].clear();
        let s = &mut self.slots[i];
        let mut n = 0;
        let mut put = |path: &mut [u8], bytes: &[u8]| -> Option<()> {
            path.get_mut(n..n + bytes.len())?.copy_from_slice(bytes);
            n += bytes.len();
            Some(())
        };
        let mut digits = [0u8; 5];
        let mut d = digits.len();
        let mut v = max_keys.max(1);
        while v > 0 {
            d -= 1;
            digits[d] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        let built = (|| {
            put(&mut s.path, root)?;
            put(&mut s.path, b"/?")?;
            if let ListFrom::Token(continuation) = from {
                put(&mut s.path, b"continuation-token=")?;
                let mut enc = [0u8; LIST_TOKEN_ENCODED_MAX];
                let len = uri_encode(continuation.as_bytes(), true, &mut enc)?;
                put(&mut s.path, &enc[..len])?;
                put(&mut s.path, b"&")?;
            }
            if let Some(delimiter) = delimiter.filter(|text| !text.is_empty()) {
                put(&mut s.path, b"delimiter=")?;
                let mut enc = [0u8; LIST_DELIMITER_ENCODED_MAX];
                let len = uri_encode(delimiter.as_bytes(), true, &mut enc)?;
                put(&mut s.path, &enc[..len])?;
                put(&mut s.path, b"&")?;
            }
            put(&mut s.path, b"list-type=2&max-keys=")?;
            put(&mut s.path, &digits[d..])?;
            for (name, value) in [
                ("&prefix=", Some(prefix).filter(|p| !p.is_empty())),
                (
                    "&start-after=",
                    match from {
                        ListFrom::After(key) => Some(key),
                        ListFrom::Start | ListFrom::Token(_) => None,
                    },
                ),
            ] {
                if let Some(value) = value {
                    put(&mut s.path, name.as_bytes())?;
                    let mut enc = [0u8; LIST_VALUE_ENCODED_MAX];
                    let len = uri_encode(value.as_bytes(), true, &mut enc)?;
                    put(&mut s.path, &enc[..len])?;
                }
            }
            Some(())
        })();
        if built.is_none() {
            return Err(SubmitError::BadKey);
        }
        (s.path_len, s.query_len) = (n, 0);
        (s.token, s.kind, s.body, s.response_buf) = (token, Kind::List, None, Some(into));
        (s.to, s.candidate, s.comparing) = (to, candidate, false);
        (s.cancelled, s.sent, s.stream, s.attempts_max) =
            (false, false, None, self.cfg.attempts_max);
        (s.attempts, s.delays, s.address_waits, s.crc) = (0, 0, 0, None);
        (s.sha256, s.exact) = (None, None);
        self.attempt(io, i);
        Ok(())
    }

    /// Erase the object at `key`. Ends with [`Outcome::Erased`], also when
    /// there was no object.
    pub fn erase<IO: Io>(&mut self, io: &mut IO, token: u64, key: &str) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        self.submit(
            io,
            token,
            key,
            Kind::Erase,
            None,
            None,
            Checksum::None,
            b"",
            to,
        )
    }
}
