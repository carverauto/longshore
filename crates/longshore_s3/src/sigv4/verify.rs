// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Verifying a request signed with SigV4 in its `Authorization` header:
//! the server's side of [`super::signature`].
//!
//! The request the client signed is rebuilt from the head as it was
//! received: the method, the canonical path and query of the target,
//! exactly the headers the signature names with their values from the
//! head, and the payload hash of `x-amz-content-sha256`. Its signature is
//! computed by the signing code with the key's secret and compared in
//! constant time. Nothing is allocated: every part is rebuilt in fixed
//! buffers on the stack, and what does not fit them is refused.
//!
//! ```text
//! let claim = claim(&head)?;                      // who says they signed it
//! let secret = table.secret(claim.access_key());  // the caller's lookup
//! verify(&head, &claim, secret, "us-east-1", "s3", now_unix_secs)?;
//! ```

use super::{signature, Request, Scope, EMPTY_SHA256, HEADERS_MAX, QUERY_MAX, UNSIGNED_PAYLOAD};
use crate::time::{amz_date, parse_amz_date, parse_http_date};

mod canon;
mod claim;
mod head;

pub(crate) use canon::query as canonical_query;
pub use canon::{QUERY_TEXT_MAX, URI_MAX};
pub use claim::{Claim, ACCESS_KEY_MAX};
pub use head::{Head, Received};

/// How far a request's date may be from the verifier's clock, either way.
pub const DATE_WINDOW_SECS: u64 = 15 * 60;

/// Longest secret a signature is verified with, in bytes.
pub const SECRET_MAX: usize = 128;

/// Why a request was not verified. A server answers each with
/// [`VerifyError::status`] and tells the client nothing more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyError {
    /// No `Authorization` header.
    Unsigned,
    /// The `Authorization` value, the target, a date or the payload hash
    /// is not in the form a signer writes, or a header that must come once
    /// came twice.
    Malformed,
    /// More headers, query parameters or bytes than the fixed buffers
    /// hold, or a secret longer than [`SECRET_MAX`].
    TooLarge,
    /// A header the signature names is not in the head, `host` is not
    /// signed, or `x-amz-content-sha256` is missing.
    MissingHeader,
    /// Signed for another region or service.
    WrongScope,
    /// No date, or the credential's day is not the request's.
    BadDate,
    /// The request's date is more than [`DATE_WINDOW_SECS`] from now.
    Stale,
    /// The signature is not the one the secret makes.
    Mismatch,
    /// A signing style not served: presigned in the query, a streaming
    /// (`aws-chunked`) body, SigV2 or SigV4a.
    NotServed,
}

impl VerifyError {
    /// The status a server answers: 501 for a style not served, 403 for
    /// every other refusal.
    #[inline]
    #[must_use]
    pub const fn status(self) -> u16 {
        match self {
            VerifyError::NotServed => 501,
            VerifyError::Unsigned
            | VerifyError::Malformed
            | VerifyError::TooLarge
            | VerifyError::MissingHeader
            | VerifyError::WrongScope
            | VerifyError::BadDate
            | VerifyError::Stale
            | VerifyError::Mismatch => 403,
        }
    }
}

/// What a head claims about its signature, after refusing the signing
/// styles not served. The caller looks up the secret of
/// [`Claim::access_key`] and gives it to [`verify`].
pub fn claim<H: Head>(head: &H) -> Result<Claim<'_>, VerifyError> {
    let (_, query) = canon::split_target(head.target());
    let streaming = head
        .header("x-amz-content-sha256", 0)
        .is_some_and(|v| v.starts_with(b"STREAMING-"));
    let mut chunked = false;
    let mut nth = 0;
    while let Some(v) = head.header("content-encoding", nth) {
        chunked |= v
            .split(|b| *b == b',')
            .any(|c| c.trim_ascii().eq_ignore_ascii_case(b"aws-chunked"));
        nth += 1;
    }
    if canon::presigned(query) || streaming || chunked {
        return Err(VerifyError::NotServed);
    }
    let value = once(head, "authorization")?.ok_or(VerifyError::Unsigned)?;
    Claim::parse(value)
}

/// Verify `head` against what it claims, with the secret of the claim's
/// access key, for a server of `region` and `service`, at `now_unix_secs`.
pub fn verify<H: Head>(
    head: &H,
    claim: &Claim<'_>,
    secret: &str,
    region: &str,
    service: &str,
    now_unix_secs: u64,
) -> Result<(), VerifyError> {
    if claim.region() != region || claim.service() != service {
        return Err(VerifyError::WrongScope);
    }
    if secret.len() > SECRET_MAX {
        return Err(VerifyError::TooLarge);
    }
    let date = when(head, claim, now_unix_secs)?;
    let payload = payload_hash(head)?;
    let method = core::str::from_utf8(head.method()).map_err(|_| VerifyError::Malformed)?;
    let (raw_path, raw_query) = canon::split_target(head.target());
    let mut uri = [0u8; URI_MAX];
    let path = canon::path(raw_path, &mut uri)?;
    let mut text = [0u8; QUERY_TEXT_MAX];
    let mut query = [("", ""); QUERY_MAX];
    let pairs = canon::query(raw_query, &mut text, &mut query)?;
    let mut headers = [("", ""); HEADERS_MAX];
    let named = signed(head, claim.signed_headers(), &mut headers)?;
    let req = Request::new(method, path, &query[..pairs], &headers[..named], payload);
    let scope = Scope::new(claim.access_key(), secret, region, service, &date);
    let expected = signature(&req, &scope).map_err(|_| VerifyError::TooLarge)?;
    if same(&expected, claim.signature()) {
        Ok(())
    } else {
        Err(VerifyError::Mismatch)
    }
}

/// The one value of a header that must not come twice.
fn once<'s, H: Head>(head: &'s H, name: &'s str) -> Result<Option<&'s [u8]>, VerifyError> {
    match (head.header(name, 0), head.header(name, 1)) {
        (_, Some(_)) => Err(VerifyError::Malformed),
        (value, None) => Ok(value),
    }
}

/// The request's time as SigV4 signs it, `YYYYMMDDTHHMMSSZ`, from
/// `x-amz-date` or else `date`: on the claim's day and within the window.
fn when<H: Head>(head: &H, claim: &Claim<'_>, now: u64) -> Result<[u8; 16], VerifyError> {
    let (secs, stamp) = match once(head, "x-amz-date")? {
        Some(text) => {
            let secs = parse_amz_date(text).ok_or(VerifyError::BadDate)?;
            (secs, amz_date(secs))
        }
        None => {
            let text = once(head, "date")?.ok_or(VerifyError::BadDate)?;
            let secs = parse_http_date(text).ok_or(VerifyError::BadDate)?;
            (secs, amz_date(secs))
        }
    };
    if stamp[..8] != claim.date()[..] {
        return Err(VerifyError::BadDate);
    }
    if secs.abs_diff(now) > DATE_WINDOW_SECS {
        return Err(VerifyError::Stale);
    }
    Ok(stamp)
}

/// `x-amz-content-sha256`: `UNSIGNED-PAYLOAD` or a SHA-256 in lower-case
/// hex. The body is not hashed here: a hash the client gives is signed
/// over, and the body is not checked against it.
fn payload_hash<H: Head>(head: &H) -> Result<&str, VerifyError> {
    let value = once(head, "x-amz-content-sha256")?.ok_or(VerifyError::MissingHeader)?;
    let hex = value.len() == EMPTY_SHA256.len()
        && value.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if value == UNSIGNED_PAYLOAD.as_bytes() || hex {
        core::str::from_utf8(value).map_err(|_| VerifyError::Malformed)
    } else {
        Err(VerifyError::Malformed)
    }
}

/// Every value of every header `names` lists, into `out`: a name given on
/// several lines is several pairs, which the signer joins. Returns how
/// many pairs there are.
fn signed<'s, H: Head>(
    head: &'s H,
    names: &'s str,
    out: &mut [(&'s str, &'s str); HEADERS_MAX],
) -> Result<usize, VerifyError> {
    let mut n = 0;
    let mut host = false;
    for name in names.split(';') {
        host |= name == "host";
        let mut nth = 0;
        while let Some(value) = head.header(name, nth) {
            let text = core::str::from_utf8(value).map_err(|_| VerifyError::Malformed)?;
            *out.get_mut(n).ok_or(VerifyError::TooLarge)? = (name, text);
            (n, nth) = (n + 1, nth + 1);
        }
        if nth == 0 {
            return Err(VerifyError::MissingHeader);
        }
    }
    if host {
        Ok(n)
    } else {
        Err(VerifyError::MissingHeader)
    }
}

/// Whether two signatures are equal, in time that does not depend on
/// where they first differ.
fn same(a: &[u8; 64], b: &[u8; 64]) -> bool {
    let mut differ = 0u8;
    for (x, y) in a.iter().zip(b) {
        differ |= core::hint::black_box(x ^ y);
    }
    core::hint::black_box(differ) == 0
}

#[cfg(test)]
mod tests;
