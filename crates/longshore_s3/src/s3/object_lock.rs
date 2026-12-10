// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! S3 Object Lock operations on [`S3`]: bucket configuration, object
//! retention, object legal hold, and versioned/governance-bypass deletes.
//!
//! All operations are reported (`Outcome::Report`), refuse `Vendor::Gcs` with
//! `SubmitError::Unsupported`, and support `*_with` header overrides.

use super::consts::NO_OPTIONS;
use super::exact::{version_query, Exact};
use super::*;
use crate::report::{Limit, VersionId};

impl S3 {
    /// Read the bucket's Object Lock configuration (`GET <root>/?object-lock`).
    ///
    /// The response XML body is written into `into` (`Answer::body_len` bytes)
    /// and may be parsed with
    /// [`ObjectLockConfiguration::parse`](crate::object_lock::ObjectLockConfiguration::parse).
    pub fn get_object_lock_configuration<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        into: BufId,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        self.get_object_lock_configuration_with(io, token, into, &NO_OPTIONS, limit)
    }

    /// [`S3::get_object_lock_configuration`], also sending `headers`.
    pub fn get_object_lock_configuration_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        into: BufId,
        headers: &Options,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        self.submit_exact(
            io,
            token,
            "",
            Kind::GetObjectLockConfiguration,
            None,
            Some(into),
            Checksum::None,
            b"object-lock",
            Exact::asking(None, None),
            limit,
            headers,
            to,
        )
    }

    /// Set the bucket's Object Lock configuration (`PUT <root>/?object-lock`).
    ///
    /// `body` holds `len` bytes of XML written by
    /// [`write_object_lock_configuration`](crate::object_lock::write_object_lock_configuration).
    /// Sends a computed CRC-64/NVME integrity header unless `headers` in
    /// [`S3::put_object_lock_configuration_with`] supplies `Content-MD5` or an
    /// `x-amz-checksum-*` value.
    pub fn put_object_lock_configuration<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        body: BufId,
        len: u32,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        self.put_object_lock_configuration_with(io, token, body, len, &NO_OPTIONS, limit)
    }

    /// [`S3::put_object_lock_configuration`], also sending `headers`.
    pub fn put_object_lock_configuration_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        body: BufId,
        len: u32,
        headers: &Options,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        let checksum = put_xml_checksum(headers);
        self.submit_exact(
            io,
            token,
            "",
            Kind::PutObjectLockConfiguration,
            Some((body, len)),
            None,
            checksum,
            b"object-lock",
            Exact::asking(None, None),
            limit,
            headers,
            to,
        )
    }

    /// Read an object version's retention (`GET <root>/<key>?retention`).
    ///
    /// The response XML body is written into `into` (`Answer::body_len` bytes)
    /// and may be parsed with
    /// [`Retention::parse`](crate::object_lock::Retention::parse).
    pub fn get_object_retention<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        version: Option<&VersionId>,
        into: BufId,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        self.get_object_retention_with(io, token, key, version, into, &NO_OPTIONS, limit)
    }

    /// [`S3::get_object_retention`], also sending `headers`.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn get_object_retention_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        version: Option<&VersionId>,
        into: BufId,
        headers: &Options,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        let mut query = [0u8; QUERY_MAX];
        let n = subresource_query(b"retention", version, &mut query);
        self.submit_exact(
            io,
            token,
            key,
            Kind::GetObjectRetention,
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

    /// Set or clear an object version's retention (`PUT <root>/<key>?retention`).
    ///
    /// `body` holds `len` bytes of XML written by
    /// [`write_retention`](crate::object_lock::write_retention). When
    /// `bypass_governance` is `true`, sends `x-amz-bypass-governance-retention: true`
    /// unless overridden in `headers`.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn put_object_retention<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        version: Option<&VersionId>,
        body: BufId,
        len: u32,
        bypass_governance: bool,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        self.put_object_retention_with(
            io,
            token,
            key,
            version,
            body,
            len,
            bypass_governance,
            &NO_OPTIONS,
            limit,
        )
    }

    /// [`S3::put_object_retention`], also sending `headers`.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn put_object_retention_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        version: Option<&VersionId>,
        body: BufId,
        len: u32,
        bypass_governance: bool,
        headers: &Options,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        let mut query = [0u8; QUERY_MAX];
        let n = subresource_query(b"retention", version, &mut query);
        let checksum = put_xml_checksum(headers);
        self.submit_exact(
            io,
            token,
            key,
            Kind::PutObjectRetention { bypass_governance },
            Some((body, len)),
            None,
            checksum,
            &query[..n],
            Exact::asking(None, None),
            limit,
            headers,
            to,
        )
    }

    /// Read an object version's legal hold (`GET <root>/<key>?legal-hold`).
    ///
    /// The response XML body is written into `into` (`Answer::body_len` bytes)
    /// and may be parsed with
    /// [`LegalHold::parse_xml`](crate::object_lock::LegalHold::parse_xml).
    pub fn get_object_legal_hold<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        version: Option<&VersionId>,
        into: BufId,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        self.get_object_legal_hold_with(io, token, key, version, into, &NO_OPTIONS, limit)
    }

    /// [`S3::get_object_legal_hold`], also sending `headers`.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn get_object_legal_hold_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        version: Option<&VersionId>,
        into: BufId,
        headers: &Options,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        let mut query = [0u8; QUERY_MAX];
        let n = subresource_query(b"legal-hold", version, &mut query);
        self.submit_exact(
            io,
            token,
            key,
            Kind::GetObjectLegalHold,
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

    /// Set an object version's legal hold (`PUT <root>/<key>?legal-hold`).
    ///
    /// `body` holds `len` bytes of XML written by
    /// [`write_legal_hold`](crate::object_lock::write_legal_hold).
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn put_object_legal_hold<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        version: Option<&VersionId>,
        body: BufId,
        len: u32,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        self.put_object_legal_hold_with(io, token, key, version, body, len, &NO_OPTIONS, limit)
    }

    /// [`S3::put_object_legal_hold`], also sending `headers`.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn put_object_legal_hold_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        version: Option<&VersionId>,
        body: BufId,
        len: u32,
        headers: &Options,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        let mut query = [0u8; QUERY_MAX];
        let n = subresource_query(b"legal-hold", version, &mut query);
        let checksum = put_xml_checksum(headers);
        self.submit_exact(
            io,
            token,
            key,
            Kind::PutObjectLegalHold,
            Some((body, len)),
            None,
            checksum,
            &query[..n],
            Exact::asking(None, None),
            limit,
            headers,
            to,
        )
    }

    /// Delete an object or a specific version (`DELETE <root>/<key>` with
    /// optional `?versionId=...`), reporting the exact store answer via
    /// [`Outcome::Report`].
    ///
    /// When `bypass_governance` is `true`, sends
    /// `x-amz-bypass-governance-retention: true` unless overridden in `headers`.
    pub fn erase_version<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        version: Option<&VersionId>,
        bypass_governance: bool,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        self.erase_version_with(
            io,
            token,
            key,
            version,
            bypass_governance,
            &NO_OPTIONS,
            limit,
        )
    }

    /// [`S3::erase_version`], also sending `headers`.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn erase_version_with<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        version: Option<&VersionId>,
        bypass_governance: bool,
        headers: &Options,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        let to = self.aimed.take();
        let mut query = [0u8; QUERY_MAX];
        let n = version_query(version, &mut query);
        self.submit_exact(
            io,
            token,
            key,
            Kind::EraseVersion { bypass_governance },
            None,
            None,
            Checksum::None,
            &query[..n],
            Exact::asking(None, None),
            limit,
            headers,
            to,
        )
    }
}

fn put_xml_checksum(headers: &Options) -> Checksum {
    if headers.carries_amz_checksum() {
        Checksum::None
    } else {
        Checksum::Compute
    }
}

fn subresource_query(
    subresource: &[u8],
    version: Option<&VersionId>,
    out: &mut [u8; QUERY_MAX],
) -> usize {
    out[..subresource.len()].copy_from_slice(subresource);
    let Some(version) = version else {
        return subresource.len();
    };
    let mut n = subresource.len();
    out[n] = b'&';
    n += 1;
    let name = b"versionId=";
    out[n..n + name.len()].copy_from_slice(name);
    n += name.len();
    #[expect(
        clippy::expect_used,
        reason = "QUERY_MAX is sized for subresource + '&versionId=' + VERSION_ID_MAX bytes encoded"
    )]
    let encoded = uri_encode(version.as_bytes(), true, &mut out[n..])
        .expect("QUERY_MAX holds subresource and any version id encoded");
    n + encoded
}
