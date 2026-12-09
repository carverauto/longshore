// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! S3 Object Lock operations through the shareable [`Client`]: bucket lock
//! configuration, object retention, object legal hold, and versioned deletes.
//!
//! All Object Lock operations bypass cache shards and go directly to the
//! origin store, reporting the store's exact answer via [`Report`]. When a
//! key-mutating operation (`put_object_retention`, `put_object_legal_hold`, or
//! `erase_version`) completes on a cached client, the lane records the key and
//! notifies its cache owner (`?x-longshore-notice`) so subsequent reads do not
//! observe stale cached data.

use super::exact::report_of;
use super::lane::Kind;
use super::{request, Budget, Buffer, Client, Error, Pending};
use crate::object_lock::{
    write_legal_hold, write_object_lock_configuration, write_retention, LegalHold,
    ObjectLockConfiguration, Retention,
};
use crate::report::{Expect, Report, VersionId};

impl Client {
    /// Read the bucket's Object Lock configuration (`GET /?object-lock`) into
    /// `into`, within `budget`.
    ///
    /// On success, the response XML is in the returned buffer (`body_len` bytes)
    /// and may be parsed with [`ObjectLockConfiguration::parse`].
    pub fn get_object_lock_configuration(
        &self,
        into: Buffer,
        budget: Budget,
    ) -> Pending<(Result<Report, Error>, Buffer)> {
        let (lane, buf, alive) = into.into_parts();
        Pending::new(
            (lane, alive),
            "",
            Kind::GetObjectLockConfiguration,
            Some(buf),
            0,
            None,
            report_of,
        )
        .within(budget, &Expect::default())
    }

    /// Set the bucket's Object Lock configuration (`PUT /?object-lock`), using
    /// `scratch` to hold the serialized XML body within `budget`.
    ///
    /// Returns `(Err(Error::TooLong), scratch)` if `scratch` is smaller than the
    /// serialized XML document.
    pub fn put_object_lock_configuration(
        &self,
        config: &ObjectLockConfiguration,
        mut scratch: Buffer,
        budget: Budget,
    ) -> Pending<(Result<Report, Error>, Buffer)> {
        let (len, early) = serialize_into(&mut scratch, |out| {
            write_object_lock_configuration(out, config)
        });
        let (lane, buf, alive) = scratch.into_parts();
        Pending::new(
            (lane, alive),
            "",
            Kind::PutObjectLockConfiguration,
            Some(buf),
            len,
            early,
            report_of,
        )
        .within(budget, &Expect::default())
    }

    /// Read an object version's retention (`GET /<key>?retention`) into `into`,
    /// within `budget`.
    ///
    /// On success, the response XML is in the returned buffer (`body_len` bytes)
    /// and may be parsed with [`Retention::parse`].
    pub fn get_object_retention(
        &self,
        key: &str,
        version: Option<&VersionId>,
        into: Buffer,
        budget: Budget,
    ) -> Pending<(Result<Report, Error>, Buffer)> {
        let (lane, buf, alive) = into.into_parts();
        let expect = Expect::default().with_version(version.copied());
        Pending::new(
            (lane, alive),
            key,
            Kind::GetObjectRetention,
            Some(buf),
            0,
            None,
            report_of,
        )
        .within(budget, &expect)
    }

    /// Set or clear an object version's retention (`PUT /<key>?retention`),
    /// using `scratch` to hold the serialized XML body within `budget`.
    ///
    /// Pass `None` for `retention` to clear governance retention when
    /// `bypass_governance` is `true`. Returns `(Err(Error::TooLong), scratch)`
    /// if `scratch` is smaller than the serialized XML document.
    pub fn put_object_retention(
        &self,
        key: &str,
        version: Option<&VersionId>,
        retention: Option<&Retention>,
        bypass_governance: bool,
        mut scratch: Buffer,
        budget: Budget,
    ) -> Pending<(Result<Report, Error>, Buffer)> {
        let (len, early) = serialize_into(&mut scratch, |out| write_retention(out, retention));
        let (lane, buf, alive) = scratch.into_parts();
        let expect = Expect::default().with_version(version.copied());
        Pending::new(
            (lane, alive),
            key,
            Kind::PutObjectRetention { bypass_governance },
            Some(buf),
            len,
            early,
            report_of,
        )
        .within(budget, &expect)
    }

    /// Read an object version's legal hold (`GET /<key>?legal-hold`) into `into`,
    /// within `budget`.
    ///
    /// On success, the response XML is in the returned buffer (`body_len` bytes)
    /// and may be parsed with [`LegalHold::parse_xml`].
    pub fn get_object_legal_hold(
        &self,
        key: &str,
        version: Option<&VersionId>,
        into: Buffer,
        budget: Budget,
    ) -> Pending<(Result<Report, Error>, Buffer)> {
        let (lane, buf, alive) = into.into_parts();
        let expect = Expect::default().with_version(version.copied());
        Pending::new(
            (lane, alive),
            key,
            Kind::GetObjectLegalHold,
            Some(buf),
            0,
            None,
            report_of,
        )
        .within(budget, &expect)
    }

    /// Set an object version's legal hold (`PUT /<key>?legal-hold`), using
    /// `scratch` to hold the serialized XML body within `budget`.
    ///
    /// Returns `(Err(Error::TooLong), scratch)` if `scratch` is smaller than the
    /// serialized XML document.
    pub fn put_object_legal_hold(
        &self,
        key: &str,
        version: Option<&VersionId>,
        hold: LegalHold,
        mut scratch: Buffer,
        budget: Budget,
    ) -> Pending<(Result<Report, Error>, Buffer)> {
        let (len, early) = serialize_into(&mut scratch, |out| write_legal_hold(out, hold));
        let (lane, buf, alive) = scratch.into_parts();
        let expect = Expect::default().with_version(version.copied());
        Pending::new(
            (lane, alive),
            key,
            Kind::PutObjectLegalHold,
            Some(buf),
            len,
            early,
            report_of,
        )
        .within(budget, &expect)
    }

    /// Delete an object or a specific version (`DELETE /<key>` with optional
    /// `?versionId=...`) within `budget`, reporting the store's exact answer.
    ///
    /// Uses no lent buffer and runs on the least-busy open I/O thread.
    pub fn erase_version(
        &self,
        key: &str,
        version: Option<&VersionId>,
        bypass_governance: bool,
        budget: Budget,
    ) -> Pending<Result<Report, Error>> {
        let expect = Expect::default().with_version(version.copied());
        self.unbuffered(
            &request(0, key, Kind::EraseVersion { bypass_governance }, 0, 0),
            report_of,
        )
        .within(budget, &expect)
    }
}

fn serialize_into(
    scratch: &mut Buffer,
    write: impl FnOnce(&mut [u8]) -> Option<usize>,
) -> (u32, Option<Error>) {
    if scratch.is_void() {
        return (0, Some(Error::Closed));
    }
    match write(scratch.as_mut_slice()) {
        Some(n) => (n as u32, None),
        None => (0, Some(Error::TooLong)),
    }
}
