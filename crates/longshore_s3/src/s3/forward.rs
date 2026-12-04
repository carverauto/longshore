// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Calls a relay sends on for its client: a DELETE and an abort with the
//! client's headers, and any request as the client made it
//! ([`S3::forward`]): its method, its key or none, its query, its headers
//! and its body, signed with the store's own credentials, its answer
//! reported as the store gave it.

use super::exact::Exact;
use super::*;
use crate::report::Limit;
use crate::sigv4::verify::{canonical_query, QUERY_TEXT_MAX};

/// The method of a request sent on as it came.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Method {
    /// `GET`.
    Get,
    /// `HEAD`: no body comes back.
    Head,
    /// `PUT`.
    Put,
    /// `POST`.
    Post,
    /// `DELETE`.
    Delete,
    /// `OPTIONS`.
    Options,
}

impl Method {
    /// The method as the request line carries it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Head => "HEAD",
            Method::Put => "PUT",
            Method::Post => "POST",
            Method::Delete => "DELETE",
            Method::Options => "OPTIONS",
        }
    }
}

/// A request as a relay's client made it, to send on with
/// [`S3::forward`]: its method, the key it names (none for a call on the
/// bucket), its query as the client wrote it, its body, and where the
/// answer's body is to land.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Forward<'a> {
    method: Method,
    key: &'a str,
    query: &'a [u8],
    body: Option<(BufId, u32)>,
    stream: Option<u64>,
    into: Option<BufId>,
}

impl<'a> Forward<'a> {
    /// `method` on `key`, decoded; on the bucket if `key` is empty. No
    /// query, no body, and nothing to receive an answer's body into.
    #[must_use]
    pub const fn new(method: Method, key: &'a str) -> Forward<'a> {
        Forward {
            method,
            key,
            query: b"",
            body: None,
            stream: None,
            into: None,
        }
    }

    /// The query, as the client wrote it after the `?`: each name and
    /// value percent-encoded as it was, or not, and decoded once and
    /// encoded again as SigV4 has it before it is signed and sent.
    #[must_use]
    pub const fn with_query(mut self, query: &'a [u8]) -> Forward<'a> {
        self.query = query;
        self
    }

    /// `len` bytes of `buf` as the request's body.
    #[must_use]
    pub const fn with_body(mut self, buf: BufId, len: u32) -> Forward<'a> {
        self.body = Some((buf, len));
        self
    }

    /// A body of `len` bytes that arrives in pieces, each given with
    /// [`S3::feed`] once it is in a buffer, instead of one buffer. Such a
    /// call is sent once: what was sent of its body cannot be sent again.
    #[must_use]
    pub const fn with_body_stream(mut self, len: u64) -> Forward<'a> {
        self.stream = Some(len);
        self.body = None;
        self
    }

    /// The buffer the answer's body lands in, whole: an answer whose body
    /// does not fit it ends the operation unanswered
    /// ([`Error::BodyTooLarge`]). Without one, a body is kept beside the
    /// head if it fits there ([`S3::said_head`]).
    #[must_use]
    pub const fn into_buf(mut self, buf: BufId) -> Forward<'a> {
        self.into = Some(buf);
        self
    }
}

impl S3 {
    /// [`S3::erase`], also sending `headers`, every one signed: its
    /// conditions (`If-Match`, `x-amz-if-match-last-modified-time`,
    /// `x-amz-if-match-size`), MFA, a governance bypass, the payer, the
    /// expected owner, and the like.
    pub fn erase_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        headers: &Options,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        let none = Checksum::None;
        self.submit_with(io, token, key, Kind::Erase, None, none, b"", headers, to)
    }

    /// [`S3::multipart_abort`], also sending `headers`, every one signed:
    /// the payer, the expected owner, a condition on when the upload
    /// began, and the like.
    pub fn multipart_abort_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        upload: &UploadId,
        headers: &Options,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        let mut query = [0u8; QUERY_MAX];
        let n = Self::upload_query(b"", upload, &mut query);
        let none = Checksum::None;
        let kind = Kind::Abort;
        self.submit_with(io, token, key, kind, None, none, &query[..n], headers, to)
    }

    /// Send `call` on as its client made it, with `headers`, every one
    /// signed, a `Range` and an `x-amz-copy-source`
    /// among them if it was given ([`Options::forwarded`]), within `limit`: for a relay of a call it has
    /// no operation of its own for. The body, if any, is sent as
    /// `UNSIGNED-PAYLOAD`. The outcome is always [`Outcome::Report`], and
    /// [`S3::said_head`] gives the answer whole.
    ///
    /// Refused, and nothing sent: [`SubmitError::TooLarge`] if the query
    /// has more parameters than SigV4 signs here
    /// ([`crate::sigv4::QUERY_MAX`]) or the target does not fit a request
    /// slot; [`SubmitError::BadKey`] for a key too long or a query that
    /// does not decode; [`SubmitError::Unsupported`] on a store that is
    /// not S3.
    pub fn forward<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        call: &Forward<'_>,
        headers: &Options,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        if self.cfg.vendor != Vendor::S3 {
            return Err(SubmitError::Unsupported);
        }
        let mut text = [0u8; QUERY_TEXT_MAX];
        let mut pairs = [("", ""); sigv4::QUERY_MAX];
        let count = canonical_query(call.query, &mut text, &mut pairs).map_err(|e| {
            use sigv4::verify::VerifyError as Why;
            match e {
                Why::TooLarge => SubmitError::TooLarge,
                Why::Unsigned
                | Why::Malformed
                | Why::MissingHeader
                | Why::WrongScope
                | Why::BadDate
                | Why::Stale
                | Why::Mismatch
                | Why::NotServed => SubmitError::BadKey,
            }
        })?;
        let kind = Kind::Forward {
            method: call.method,
        };
        let i = self.prepare(
            io,
            token,
            call.key,
            kind,
            call.body,
            call.into,
            Checksum::None,
            b"",
            to,
        )?;
        // The query follows the path in the order the client gave it;
        // the signer sorts what it signs.
        let s = &mut self.slots[i];
        let mut at = s.path_len;
        for (n, (name, value)) in pairs[..count].iter().enumerate() {
            let sep: &[u8] = if n == 0 { b"?" } else { b"&" };
            for part in [sep, name.as_bytes(), b"=", value.as_bytes()] {
                let room = s.path.get_mut(at..at + part.len());
                room.ok_or(SubmitError::TooLarge)?.copy_from_slice(part);
                at += part.len();
            }
        }
        s.path_len = at;
        s.stream = call.stream;
        self.give_options(i, headers);
        if call.stream.is_some() {
            self.slots[i].attempts_max = 1;
        }
        let mut asked = Exact::asking(None, None);
        asked.set_limit(limit, self.slots[i].attempts_max);
        self.slots[i].exact = Some(asked);
        self.attempt(io, i);
        Ok(())
    }

    /// Give the next piece of the body that arrives in pieces of the call
    /// with `token` ([`Forward::with_body_stream`]): `len` bytes of `buf`,
    /// sent once those before it are. The buffer is the caller's again
    /// once [`S3::taken`] counts it, or once the call ended.
    ///
    /// [`SubmitError::Busy`] if the call's request is not started yet, or
    /// as many pieces wait as one takes
    /// ([`FEED_MOST`](longshore_http_client::client::FEED_MOST)): give it
    /// again later. [`SubmitError::BadRange`] if no call in progress has
    /// that token and such a body, or the piece runs past its length.
    pub fn feed<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        buf: BufId,
        len: u32,
    ) -> Result<(), SubmitError> {
        let i = self.streaming(token).ok_or(SubmitError::BadRange)?;
        match self.client.feed(io, i as u64, buf, len) {
            Ok(()) => Ok(()),
            Err(Error::Busy) => Err(SubmitError::Busy),
            // Not yet started: no connection carries it yet.
            Err(Error::BadRequest) if !self.client.sent(i as u64) => Err(SubmitError::Busy),
            Err(_) => Err(SubmitError::BadRange),
        }
    }

    /// How many pieces fed to the call with `token` were sent whole, their
    /// buffers the caller's again: 0 before its request started, and
    /// `None` if no call in progress has that token and such a body.
    #[must_use]
    pub fn taken(&self, token: u64) -> Option<u32> {
        let i = self.streaming(token)?;
        Some(self.client.taken(i as u64).unwrap_or(0))
    }

    /// Whether the store said `100 Continue` to the call with `token`,
    /// whose body arrives in pieces: until it does, nothing of the body is
    /// sent, and a store that refuses the call answers before any is.
    #[must_use]
    pub fn continued(&self, token: u64) -> bool {
        self.streaming(token)
            .and_then(|i| self.client.continued(i as u64))
            .unwrap_or(false)
    }

    /// The slot of the call in progress with `token` and a body that
    /// arrives in pieces.
    fn streaming(&self, token: u64) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.token == token && s.stream.is_some() && s.state != State::Free)
    }

    /// Refuse `headers` that hold a `Range` or an `x-amz-copy-source`:
    /// every call but [`S3::forward`] names its own.
    pub(super) fn check_headers(&self, headers: &Options) -> Result<(), SubmitError> {
        let forwarded = crate::options::FORWARDED;
        if forwarded.iter().any(|name| headers.plain(name).is_some()) {
            return Err(SubmitError::BadRange);
        }
        Ok(())
    }
}
