// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `get_part`: read one part of a multipart upload, while it is in progress
//! or after it completed (Amazon S3's `GetPart`), and report what the store
//! answered, as `get` does.
//!
//! # Following an upload
//!
//! A writer hands a reader the upload id ([`Outcome::Begun`], or an upload
//! stream's `upload_id`), and the reader asks for part 1, 2, … in turn. It
//! knows the upload's state only from the parts it is answered
//! ([`Answer::upload_status`](crate::report::Answer::upload_status)); a 404
//! is not documented to carry it. So:
//!
//! - `NoSuchPart` after the last part read was answered in progress, or
//!   before any was read: the part is not stored yet, or the upload has
//!   completed without it. Reading the last part again tells which; until
//!   then, ask again later.
//! - `NoSuchPart` after a part answered completed: the upload has no more
//!   parts.
//! - `NoSuchUpload`: the upload was aborted, or never was. Stop.
//! - A part answered in progress may still be replaced by another
//!   `UploadPart` of the same number; a reader that needs the final bytes
//!   reads it again once the upload is completed and compares `ETag`s.
//!
//! The code of a refusal (`NoSuchPart`, `NoSuchUpload`) is in
//! [`S3::said`], as for any refusal.

use super::exact::Exact;
use super::*;
use crate::report::Limit;

impl S3 {
    /// Read part `number` of the multipart upload `upload` of `key`, or the
    /// inclusive byte `range` of that part, into `into`, within `limit`.
    /// The outcome is always [`Outcome::Report`], whose answer carries the
    /// upload's state as the store gave it.
    ///
    /// A 2xx answer with no upload state was not answered as a `GetPart`:
    /// a store that does not know the call may take it for a listing of the
    /// upload's parts or a read of the completed object, and its bytes are
    /// then not the part. A whole part is asked for with its checksums, and
    /// a CRC-64/NVME the store returns is checked against the bytes, a
    /// mismatch fetched again within `limit`; a range is not checked.
    ///
    /// Refused before anything is sent: a part number outside 1 to
    /// [`PART_NUMBER_MAX`], a range whose first byte is past its last, and
    /// Google Cloud Storage, which has no such call. Amazon S3 answers it
    /// for uploads begun after 2026-11-29 in general-purpose buckets. The
    /// module's documentation says how a reader follows an upload.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn get_part<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        upload: &UploadId,
        number: u32,
        range: Option<(u64, u64)>,
        into: BufId,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        let none = &super::consts::NO_OPTIONS;
        self.get_part_with(io, token, key, upload, number, range, into, none, limit)
    }

    /// [`S3::get_part`], also sending `headers`, as [`S3::get_with`] does:
    /// request headers such as `x-amz-request-payer` or
    /// `x-amz-expected-bucket-owner`. A version id is a query parameter, not
    /// a header, and cannot be sent this way; Amazon S3 refuses one on a
    /// `GetPart` anyway, as it refuses `If-Match` and `If-None-Match` (400
    /// `InvalidArgument`).
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn get_part_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        upload: &UploadId,
        number: u32,
        range: Option<(u64, u64)>,
        into: BufId,
        headers: &Options,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        if range.is_some_and(|(first, last)| first > last) {
            return Err(SubmitError::BadRange);
        }
        let mut query = [0u8; QUERY_MAX];
        // `part` has no value; SigV4 signs it as `part=`, and it sorts
        // before `partNumber`.
        let n = Self::part_query(b"part=&", number, upload, &mut query)?;
        self.submit_exact(
            io,
            token,
            key,
            Kind::Fetch { range },
            None,
            Some(into),
            Checksum::None,
            &query[..n],
            Exact::asking(None, None),
            limit,
            headers,
            to,
        )
    }
}
