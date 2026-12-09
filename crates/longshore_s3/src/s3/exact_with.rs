// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `put`, `head` and `get` with a caller's own headers: what a relay sends
//! on for its client, every header signed.

use super::exact::{version_query, Exact};
use super::*;
use crate::report::{Expect, Limit, Put};

impl S3 {
    /// [`S3::put`], also sending `headers`: content headers, user metadata,
    /// tagging, a storage class, access control, encryption (customer keys
    /// among them), object lock, conditions, and the like. Every one is
    /// signed. The outcome is always [`Outcome::Report`].
    ///
    /// A header among them replaces the one `options` would have the
    /// store send for the same thing: a checksum of the body (any
    /// `x-amz-checksum-` value; no checksum is then computed or sent
    /// besides it), `x-amz-server-side-encryption`, `If-None-Match`, and
    /// `x-amz-object-lock-*`.
    /// `Content-MD5` replaces nothing: it is sent beside the computed
    /// checksum, which still confirms a write whose answer was lost.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn put_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        body: BufId,
        len: u32,
        options: &Put,
        headers: &Options,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        let kind = Kind::Store {
            no_clobber: options.no_clobber,
        };
        let asked = Exact::asking(None, options.encryption).with_object_lock(options.object_lock);
        let body = Some((body, len));
        let checksum = options.checksum;
        self.submit_exact(
            io,
            token,
            key,
            kind,
            body,
            None,
            checksum,
            &[],
            asked,
            limit,
            headers,
            to,
        )
    }

    /// [`S3::head`], also sending `headers`: a customer's encryption key,
    /// conditions such as `If-None-Match` or `If-Modified-Since`, the
    /// payer, and the like. An `If-Match` among them replaces the one
    /// `expect` would have sent.
    pub fn head_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        expect: &Expect,
        headers: &Options,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        let asked = Exact::asking(expect.etag.as_ref(), None);
        let mut query = [0u8; QUERY_MAX];
        let n = version_query(expect.version.as_ref(), &mut query);
        self.submit_exact(
            io,
            token,
            key,
            Kind::Stat,
            None,
            None,
            Checksum::None,
            &query[..n],
            asked,
            limit,
            headers,
            to,
        )
    }

    /// [`S3::get`], also sending `headers`, as [`S3::head_with`] does.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn get_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        range: Option<(u64, u64)>,
        expect: &Expect,
        into: BufId,
        headers: &Options,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        if range.is_some_and(|(first, last)| first > last) {
            return Err(SubmitError::BadRange);
        }
        let asked = Exact::asking(expect.etag.as_ref(), None);
        let mut query = [0u8; QUERY_MAX];
        let n = version_query(expect.version.as_ref(), &mut query);
        self.submit_exact(
            io,
            token,
            key,
            Kind::Fetch { range },
            None,
            Some(into),
            Checksum::None,
            &query[..n],
            asked,
            limit,
            headers,
            to,
        )
    }
}
