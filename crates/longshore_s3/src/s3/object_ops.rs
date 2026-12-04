// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Operations beyond storing and fetching bytes: asking about an object,
//! storing with optional headers, copying inside the store, erasing many
//! keys at once, listing one level of a hierarchy, and presigned URLs.

use super::*;
use crate::presign::{self, Access, PresignError};

impl S3 {
    /// Ask the store about `key` without fetching it. The outcome is
    /// [`Outcome::Stat`], or [`Outcome::NotFound`].
    ///
    /// With `into`, the response head is copied into that buffer so that
    /// headers [`Stat`] has no field for can be read with
    /// [`crate::stat::header_in`].
    pub fn stat<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        into: Option<BufId>,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        self.submit(
            io,
            token,
            key,
            Kind::Stat,
            None,
            into,
            Checksum::None,
            b"",
            to,
        )
    }

    /// What the response on `conn` says about its object.
    pub(super) fn stat_of<IO: Io>(&self, io: &mut IO, into: Option<BufId>, conn: u32) -> Stat {
        Stat {
            size: self.client.content_length(conn).unwrap_or(0),
            modified: self
                .client
                .header(io, conn, "last-modified")
                .and_then(parse_http_date),
            checksum: self.stored_checksum(io, conn),
            tag: self.client.header(io, conn, "etag").and_then(PartTag::new),
            head_len: into.map_or(0, |buf| self.client.copy_head(io, conn, buf)),
        }
    }

    /// [`S3::store`] with optional headers: content type, metadata and so on.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn store_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        body: BufId,
        len: u32,
        checksum: Checksum,
        options: &Options,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        let kind = Kind::Store { no_clobber: false };
        self.submit_with(
            io,
            token,
            key,
            kind,
            Some((body, len)),
            checksum,
            b"",
            options,
            to,
        )
    }

    /// [`S3::store_no_clobber`] with optional headers.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn store_no_clobber_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        body: BufId,
        len: u32,
        checksum: Checksum,
        options: &Options,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        let kind = Kind::Store { no_clobber: true };
        self.submit_with(
            io,
            token,
            key,
            kind,
            Some((body, len)),
            checksum,
            b"",
            options,
            to,
        )
    }

    /// [`S3::multipart_begin`] with optional headers. They describe the
    /// object the upload will become.
    pub fn multipart_begin_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        checksums: bool,
        options: &Options,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        let checksums = checksums && self.cfg.vendor == Vendor::S3;
        let kind = Kind::Begin { checksums };
        self.submit_with(
            io,
            token,
            key,
            kind,
            None,
            Checksum::None,
            b"uploads=",
            options,
            to,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "`prepare`'s arguments plus the optional headers that the `_with` methods pass through"
    )]
    pub(super) fn submit_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        kind: Kind,
        body: Option<(BufId, u32)>,
        checksum: Checksum,
        query: &[u8],
        options: &Options,
        to: Option<(SocketAddr, u16)>,
    ) -> Result<(), SubmitError> {
        self.check_headers(options)?;
        let i = self.prepare(io, token, key, kind, body, None, checksum, query, to)?;
        self.give_options(i, options);
        self.attempt(io, i);
        Ok(())
    }

    /// Copy the object at `from_key` to `to_key` inside the store. No bytes
    /// pass through the client. The outcome is [`Outcome::Copied`], or
    /// [`Outcome::NotFound`] for a missing source. For S3, success requires
    /// HTTP 200 with a valid UTF-8 XML 1.0 `CopyObjectResult` document.
    /// S3 reports a missing source with a valid `NoSuchKey` error document
    /// in either HTTP 200 or 404. An HTTP 404 from Google Cloud Storage
    /// also maps to [`Outcome::NotFound`].
    ///
    /// The source bucket is this store's own. With the bucket in the host
    /// name it is found by [`bucket_in_host`]; on a store whose endpoint
    /// that cannot recognise, a bucket whose name contains dots must be
    /// addressed in the path instead. A host that is an IP address names
    /// no bucket, so there a copy without the bucket in the path is
    /// refused with [`SubmitError::BadKey`].
    pub fn copy<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        from_key: &str,
        to_key: &str,
    ) -> Result<(), SubmitError> {
        self.copy_with(io, token, from_key, to_key, &consts::NO_OPTIONS)
    }

    /// [`S3::copy`], also sending `headers`, every one signed: the
    /// directives (`x-amz-metadata-directive`, `x-amz-tagging-directive`),
    /// the conditions on the source (`x-amz-copy-source-if-match` and the
    /// like) and its customer key, and the new object's metadata,
    /// encryption, storage class and so on. The source itself is named by
    /// `from_key`.
    pub fn copy_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        from_key: &str,
        to_key: &str,
        headers: &Options,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        if from_key.is_empty() {
            return Err(SubmitError::BadKey);
        }
        // The source is named as "/bucket/key". The bucket is the one in
        // the path, or else the one the host names before the endpoint.
        let mut source = [0u8; QUERY_MAX];
        let bucket = match &self.cfg.bucket_in_path {
            Some(bucket) => bucket.as_bytes(),
            None if ip_literal_authority(&self.cfg.host).is_some() => {
                return Err(SubmitError::BadKey)
            }
            None => bucket_in_host(self.cfg.vendor, &self.cfg.host).as_bytes(),
        };
        let key_at = bucket.len() + 2;
        if key_at >= source.len() {
            return Err(SubmitError::BadKey);
        }
        source[0] = b'/';
        source[1..key_at - 1].copy_from_slice(bucket);
        source[key_at - 1] = b'/';
        let n = key_at
            + uri_encode(from_key.as_bytes(), false, &mut source[key_at..])
                .ok_or(SubmitError::BadKey)?;
        let (kind, none) = (Kind::Copy, Checksum::None);
        self.submit_with(
            io,
            token,
            to_key,
            kind,
            None,
            none,
            &source[..n],
            headers,
            to,
        )
    }

    /// Erase the keys named in `manifest`, `len` bytes written by
    /// [`crate::erase::write_manifest`]: up to 1000 in one request.
    /// The outcome is [`Outcome::ErasedMany`] with the store's report in
    /// `into`. A key that was not there counts as erased.
    /// Use [`S3::erase_many_with`] to supply request headers.
    ///
    /// Google Cloud Storage has no such request: [`SubmitError::Unsupported`].
    pub fn erase_many<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        manifest: BufId,
        len: u32,
        into: BufId,
    ) -> Result<(), SubmitError> {
        self.erase_many_with(io, token, manifest, len, into, &consts::NO_OPTIONS)
    }

    /// [`S3::erase_many`], also sending `headers`, every one signed.
    /// Supply `Content-MD5` for an endpoint that requires it, or
    /// `x-amz-bypass-governance-retention` when bypassing governance retention.
    ///
    /// When `headers` carries a payload integrity header (`content-md5` or an
    /// `x-amz-checksum-*` value header), that header is sent instead of the
    /// computed CRC-64/NVME checksum. Otherwise, the store's required
    /// CRC-64/NVME integrity header is computed and sent. With `Content-MD5`
    /// the CRC is still computed, unsent, so a manifest the store refuses
    /// as damaged (`BadDigest`) is sent again; with an `x-amz-checksum-*`
    /// value it is not.
    ///
    /// Google Cloud Storage has no such request: [`SubmitError::Unsupported`].
    pub fn erase_many_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        manifest: BufId,
        len: u32,
        into: BufId,
        headers: &Options,
    ) -> Result<(), SubmitError> {
        // An aim is for this submission, taken or not.
        let to = self.aimed.take();
        if self.cfg.vendor != Vendor::S3 {
            return Err(SubmitError::Unsupported);
        }
        self.check_headers(headers)?;
        let i = self.slots[..self.cfg.requests_max as usize]
            .iter()
            .position(|s| s.state == State::Free)
            .ok_or(SubmitError::Busy)?;
        // The store requires an integrity header on this request. `Content-MD5`
        // stands in for it on the wire, but the CRC is kept for retries.
        let crc = (!headers.carries_amz_checksum())
            .then(|| longshore_crc::crc64_nvme(&io.buf(manifest)[..len as usize]));
        let target = b"/?delete=";
        let at = self.root.len();
        self.options[i].clear();
        let s = &mut self.slots[i];
        (s.to, s.cancelled, s.sent) = (to, false, false);
        s.attempts_max = self.cfg.attempts_max;
        s.stream = None;
        s.path[..at].copy_from_slice(self.root.as_bytes());
        s.path[at..at + target.len()].copy_from_slice(target);
        s.path_len = at + target.len();
        s.query_len = 0;
        s.token = token;
        s.kind = Kind::EraseMany;
        s.body = Some((manifest, len));
        s.response_buf = Some(into);
        (s.candidate, s.comparing) = (false, false);
        (s.attempts, s.delays, s.address_waits, s.crc) = (0, 0, 0, crc);
        (s.sha256, s.exact) = (None, None);
        self.give_options(i, headers);
        self.attempt(io, i);
        Ok(())
    }

    /// [`S3::list`] with a delimiter. Keys that contain the delimiter after
    /// `prefix` are not listed themselves: the listing reports the part of
    /// each up to and including the delimiter once, among its
    /// [`common prefixes`](crate::list::Listing::common_prefixes).
    /// With `/` this lists one level of a hierarchy.
    ///
    /// To page, use [`S3::list_continue`] with the token the truncated page
    /// returned. Paging by `start_after` does not work with a delimiter when
    /// a page ends on a common prefix: no key skips everything under a
    /// prefix, so the prefix would be reported again.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn list_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        prefix: &str,
        start_after: Option<&str>,
        max_keys: u16,
        delimiter: Option<&str>,
        into: BufId,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        let from = start_after.map_or(submit::ListFrom::Start, submit::ListFrom::After);
        self.submit_list(io, token, prefix, from, max_keys, delimiter, into, to)
    }

    /// The next page of a truncated listing. `continuation` is the token
    /// that page returned
    /// ([`Listing::next_token_raw`](crate::list::Listing::next_token_raw),
    /// decoded with [`unescape`](crate::list::unescape)). `prefix`,
    /// `max_keys` and `delimiter` must be what the listing was started with.
    /// A token longer than [`LIST_TOKEN_ENCODED_MAX`] once encoded is
    /// refused as [`SubmitError::BadKey`].
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn list_continue<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        prefix: &str,
        continuation: &str,
        max_keys: u16,
        delimiter: Option<&str>,
        into: BufId,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        if continuation.is_empty() {
            return Err(SubmitError::BadKey);
        }
        let from = submit::ListFrom::Token(continuation);
        self.submit_list(io, token, prefix, from, max_keys, delimiter, into, to)
    }

    /// Write a presigned URL for `key` into `out` and return its length:
    /// a URL whose holder may fetch or store that one object for
    /// `expires_secs`, signed with the credentials in use now. Nothing is
    /// sent. See [`crate::presign`].
    pub fn presign<IO: Io>(
        &self,
        io: &mut IO,
        out: &mut [u8],
        access: Access,
        key: &str,
        expires_secs: u32,
    ) -> Result<usize, PresignError> {
        if self.cfg.vendor != Vendor::S3 {
            return Err(PresignError::NotSigningCredentials);
        }
        let default_port = if self.secure { 443 } else { 80 };
        let mut authority = [0u8; 253 + 6];
        let host = self.cfg.host.as_bytes();
        let mut n = host.len();
        if n > 253 {
            return Err(PresignError::OutputTooSmall);
        }
        authority[..n].copy_from_slice(host);
        if self.cfg.port != default_port {
            authority[n] = b':';
            n += 1;
            let mut digits = [0u8; 5];
            let mut port = self.cfg.port;
            let mut d = digits.len();
            loop {
                d -= 1;
                digits[d] = b'0' + (port % 10) as u8;
                port /= 10;
                if port == 0 {
                    break;
                }
            }
            authority[n..n + digits.len() - d].copy_from_slice(&digits[d..]);
            n += digits.len() - d;
        }
        let target = presign::Target::new(
            if self.secure { "https" } else { "http" },
            crate::text::written(&authority[..n]),
            &self.root,
            &self.cfg.region,
            &self.creds[self.active],
        );
        presign::presign(out, &target, access, key, io.unix_secs(), expires_secs)
    }
}

/// The IP address `host` names, if it is an address rather than a name:
/// IPv4 or bare IPv6, or either in authority form with a port, IPv6 in
/// brackets with or without one.
pub(crate) fn ip_literal_authority(host: &str) -> Option<std::net::IpAddr> {
    if let Ok(at) = host.parse::<SocketAddr>() {
        return Some(at.ip());
    }
    if let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return inner
            .parse::<std::net::Ipv6Addr>()
            .ok()
            .map(std::net::IpAddr::V6);
    }
    host.parse::<std::net::IpAddr>().ok()
}
