// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Multipart upload: begin, store parts, complete or abort.
//!
//! An upload removes the limit of one buffer per object. The caller keeps
//! the [`UploadId`] from [`Outcome::Begun`] and the [`PartTag`] and checksum
//! from each [`Outcome::PartStored`], writes the list of parts into a registered buffer
//! with [`multipart::write_manifest`], and completes. Parts may be stored
//! concurrently and in any order.
//!
//! An upload that is neither completed nor aborted keeps its parts in the
//! store. A bucket rule that expires incomplete uploads is the backstop.

use super::*;
use crate::multipart::CopyAnswer;

impl S3 {
    /// `name=` followed by the encoded upload id, after `prefix`.
    #[expect(
        clippy::expect_used,
        reason = "QUERY_MAX is sized for UPLOAD_ID_MAX bytes encoded, the most an UploadId holds"
    )]
    pub(super) fn upload_query(
        prefix: &[u8],
        upload: &UploadId,
        out: &mut [u8; QUERY_MAX],
    ) -> usize {
        let mut n = prefix.len();
        out[..n].copy_from_slice(prefix);
        out[n..n + 9].copy_from_slice(b"uploadId=");
        n += 9;
        n + uri_encode(upload.as_bytes(), true, &mut out[n..])
            .expect("the query buffer holds any upload id fully encoded")
    }

    /// `lead`, `partNumber=` with `number`, then the upload id as
    /// [`S3::upload_query`] writes it: the query of a request about one
    /// part. A number outside 1 to [`PART_NUMBER_MAX`] is refused.
    pub(super) fn part_query(
        lead: &[u8],
        number: u32,
        upload: &UploadId,
        out: &mut [u8; QUERY_MAX],
    ) -> Result<usize, SubmitError> {
        if number == 0 || number > PART_NUMBER_MAX {
            return Err(SubmitError::BadPart);
        }
        let mut digits = [0u8; 5];
        let mut at = digits.len();
        let mut v = number;
        while v > 0 {
            at -= 1;
            digits[at] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        let mut prefix = [0u8; super::consts::PART_QUERY_PREFIX_MAX];
        let mut n = 0;
        for piece in [lead, b"partNumber=", &digits[at..], b"&"] {
            prefix[n..n + piece.len()].copy_from_slice(piece);
            n += piece.len();
        }
        Ok(Self::upload_query(&prefix[..n], upload, out))
    }

    /// Begin a multipart upload to `key`. The outcome is [`Outcome::Begun`].
    ///
    /// With `checksums`, the store is asked to keep a whole-object
    /// CRC-64/NVME, which each part and the completion can then carry. Leave
    /// it off for stores that do not support that.
    ///
    /// If the response to this call is lost the operation is sent again, and
    /// the first upload is left behind unused.
    pub fn multipart_begin<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        checksums: bool,
    ) -> Result<(), SubmitError> {
        // Google Cloud Storage takes checksums per part without being asked.
        let checksums = checksums && self.cfg.vendor == Vendor::S3;
        self.submit(
            io,
            token,
            key,
            Kind::Begin { checksums },
            None,
            None,
            Checksum::None,
            b"uploads=",
        )
    }

    /// Store `len` bytes of `body` as part `number` (1 to 10000) of an
    /// upload. The outcome is [`Outcome::PartStored`]. Storing the same
    /// number again replaces the part.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn multipart_store_part<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        upload: &UploadId,
        number: u32,
        body: BufId,
        len: u32,
        checksum: Checksum,
    ) -> Result<(), SubmitError> {
        let none = &consts::NO_OPTIONS;
        self.multipart_store_part_with(io, token, key, upload, number, body, len, checksum, none)
    }

    /// [`S3::multipart_store_part`], also sending `headers`, every one
    /// signed: `Content-MD5`, a customer's encryption key, the payer, and
    /// the like. A checksum among them (any `x-amz-checksum-` value)
    /// replaces `checksum`: none is computed or sent besides it, and the
    /// outcome's checksum is `None`. `Content-MD5` is sent beside the
    /// computed checksum, which the outcome still reports.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn multipart_store_part_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        upload: &UploadId,
        number: u32,
        body: BufId,
        len: u32,
        checksum: Checksum,
        headers: &Options,
    ) -> Result<(), SubmitError> {
        let mut query = [0u8; QUERY_MAX];
        let n = Self::part_query(b"", number, upload, &mut query)?;
        let body = Some((body, len));
        self.submit_with(
            io,
            token,
            key,
            Kind::Part,
            body,
            checksum,
            &query[..n],
            headers,
        )
    }

    /// Complete an upload. `manifest` holds `len` bytes written by
    /// [`multipart::write_manifest`]. The outcome is [`Outcome::Stored`].
    ///
    /// `object_checksum` is the checksum of the whole object, CRC-64/NVME on
    /// S3. With it the store verifies the assembled object, and a completion
    /// whose response was lost can be confirmed instead of reported as a
    /// failure. It needs an upload begun with `checksums`.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn multipart_complete<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        upload: &UploadId,
        manifest: BufId,
        len: u32,
        object_checksum: Option<u64>,
    ) -> Result<(), SubmitError> {
        let none = &consts::NO_OPTIONS;
        self.multipart_complete_with(io, token, key, upload, manifest, len, object_checksum, none)
    }

    /// [`S3::multipart_complete`], also sending `headers`, every one
    /// signed: `If-None-Match` or `If-Match`, a customer's encryption key,
    /// the payer, and the like. A whole-object checksum among them (any
    /// `x-amz-checksum-` value) replaces `object_checksum`; a completion
    /// whose answer was lost is then not confirmed by comparing checksums.
    /// `Content-MD5` covers the manifest and leaves `object_checksum` in use.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn multipart_complete_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        upload: &UploadId,
        manifest: BufId,
        len: u32,
        object_checksum: Option<u64>,
        headers: &Options,
    ) -> Result<(), SubmitError> {
        let mut query = [0u8; QUERY_MAX];
        let n = Self::upload_query(b"", upload, &mut query);
        let body = Some((manifest, len));
        let checksum = object_checksum.map_or(Checksum::None, Checksum::Provided);
        let kind = Kind::Complete;
        self.submit_with(io, token, key, kind, body, checksum, &query[..n], headers)
    }

    /// Abort an upload and discard its parts. The outcome is
    /// [`Outcome::Aborted`], also when the upload no longer exists.
    pub fn multipart_abort<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        upload: &UploadId,
    ) -> Result<(), SubmitError> {
        let mut query = [0u8; QUERY_MAX];
        let n = Self::upload_query(b"", upload, &mut query);
        self.submit(
            io,
            token,
            key,
            Kind::Abort,
            None,
            None,
            Checksum::None,
            &query[..n],
        )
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
        let mut query = [0u8; QUERY_MAX];
        let n = Self::upload_query(b"", upload, &mut query);
        let none = Checksum::None;
        let kind = Kind::Abort;
        self.submit_with(io, token, key, kind, None, none, &query[..n], headers)
    }

    /// The outcome of a multipart request that the store answered with a
    /// success status, when that needs more than the status to decide.
    /// `None` leaves the response to the common handling.
    pub(super) fn multipart_outcome<IO: Io>(
        &mut self,
        io: &mut IO,
        kind: Kind,
        r: client::Response,
        crc: Option<u64>,
    ) -> Option<Result<Outcome, Class>> {
        match kind {
            Kind::Begin { .. } => {
                let doc = self.client.discarded_body(io, r.conn());
                let upload = multipart::upload_id_in(doc).and_then(UploadId::new);
                Some(Ok(upload
                    .map_or(Outcome::Fatal(Fatal::BadResponse), |upload| {
                        Outcome::Begun { upload }
                    })))
            }
            Kind::Part => {
                let tag = self
                    .client
                    .header(io, r.conn(), "etag")
                    .and_then(PartTag::new);
                Some(Ok(tag.map_or(Outcome::Fatal(Fatal::BadResponse), |tag| {
                    Outcome::PartStored {
                        tag,
                        // A CRC-32C is not what completion lists for a part.
                        checksum: crc.filter(|_| self.cfg.vendor == Vendor::S3),
                    }
                })))
            }
            Kind::Complete | Kind::Copy => {
                // The store may take long enough to assemble or copy the object
                // that it has already sent 200 when it fails: the body says which.
                let doc = self.client.discarded_body(io, r.conn());
                if doc.is_empty() && r.body_len() > 0 {
                    return Some(Ok(Outcome::Fatal(Fatal::BadResponse)));
                }
                let mut code_buf = [0; multipart::FIELD_MAX];
                let code = if kind == Kind::Copy && self.cfg.vendor == Vendor::S3 {
                    match multipart::copy_answer(doc, &mut code_buf) {
                        CopyAnswer::Copied(_) => return None,
                        CopyAnswer::Error(b"NoSuchKey") => return Some(Ok(Outcome::NotFound)),
                        CopyAnswer::Error(code) => code,
                        CopyAnswer::Invalid => {
                            return Some(Ok(Outcome::Fatal(Fatal::ErrorDocument)))
                        }
                    }
                } else {
                    multipart::error_code_in(doc)?
                };
                const TRANSIENT: [&[u8]; 4] = [
                    b"InternalError",
                    b"SlowDown",
                    b"ServiceUnavailable",
                    b"RequestTimeout",
                ];
                Some(if TRANSIENT.contains(&code) {
                    Err(Class::RetryDelayed)
                } else {
                    Ok(Outcome::Fatal(Fatal::ErrorDocument))
                })
            }
            Kind::Store { .. }
            | Kind::Fetch { .. }
            | Kind::Erase
            | Kind::List
            | Kind::Abort
            | Kind::Stat
            | Kind::EraseMany
            | Kind::GetObjectLockConfiguration
            | Kind::PutObjectLockConfiguration
            | Kind::GetObjectRetention
            | Kind::PutObjectRetention { .. }
            | Kind::GetObjectLegalHold
            | Kind::PutObjectLegalHold
            | Kind::EraseVersion { .. } => None,
        }
    }
}
