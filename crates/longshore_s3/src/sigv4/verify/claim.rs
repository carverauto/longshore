// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The `Authorization` value a request is signed with, read in place.

use super::VerifyError;
use crate::sigv4::HEADERS_MAX;

/// Longest access key id read, in bytes.
pub const ACCESS_KEY_MAX: usize = 128;

/// The signing scheme this side verifies.
const ALGORITHM: &str = "AWS4-HMAC-SHA256";

/// Schemes that are signatures, but of a style not served: SigV2 and
/// SigV4a.
const NOT_SERVED: [&str; 2] = ["AWS", "AWS4-ECDSA-P256-SHA256"];

/// What a request's `Authorization` header claims: who signed it, for
/// which day, region and service, over which headers, and the signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Claim<'a> {
    access_key: &'a str,
    date: [u8; 8],
    region: &'a str,
    service: &'a str,
    signed_headers: &'a str,
    signature: [u8; 64],
}

impl<'a> Claim<'a> {
    /// Read an `Authorization` value of the form
    /// `AWS4-HMAC-SHA256 Credential=<id>/<yyyymmdd>/<region>/<service>/aws4_request,
    /// SignedHeaders=<a;b;c>, Signature=<64 hex>`. The three parts come in
    /// any order, each once, with or without spaces and tabs around them.
    /// The signed header names must be lower case, sorted and each listed
    /// once, as a signer lists them; the signature lower-case hex.
    pub fn parse(value: &'a [u8]) -> Result<Claim<'a>, VerifyError> {
        let text = core::str::from_utf8(value).map_err(|_| VerifyError::Malformed)?;
        let (scheme, rest) = text.split_once([' ', '\t']).unwrap_or((text, ""));
        if scheme != ALGORITHM {
            return Err(if NOT_SERVED.contains(&scheme) {
                VerifyError::NotServed
            } else {
                VerifyError::Malformed
            });
        }
        let (mut credential, mut signed, mut signature) = (None, None, None);
        for part in rest.split(',') {
            let (name, said) = part
                .trim_matches([' ', '\t'])
                .split_once('=')
                .ok_or(VerifyError::Malformed)?;
            let slot = match name {
                "Credential" => &mut credential,
                "SignedHeaders" => &mut signed,
                "Signature" => &mut signature,
                _ => return Err(VerifyError::Malformed),
            };
            if slot.replace(said).is_some() {
                return Err(VerifyError::Malformed);
            }
        }
        let (Some(credential), Some(signed), Some(signature)) = (credential, signed, signature)
        else {
            return Err(VerifyError::Malformed);
        };
        let (access_key, date, region, service) = read_credential(credential)?;
        Ok(Claim {
            access_key,
            date,
            region,
            service,
            signed_headers: read_signed_headers(signed)?,
            signature: read_signature(signature)?,
        })
    }

    /// The access key id: the caller looks its secret up with it.
    #[inline]
    #[must_use]
    pub const fn access_key(&self) -> &'a str {
        self.access_key
    }

    /// The day of the signing key, `YYYYMMDD`.
    #[inline]
    #[must_use]
    pub const fn date(&self) -> &[u8; 8] {
        &self.date
    }

    /// The region signed for.
    #[inline]
    #[must_use]
    pub const fn region(&self) -> &'a str {
        self.region
    }

    /// The service signed for, such as `s3`.
    #[inline]
    #[must_use]
    pub const fn service(&self) -> &'a str {
        self.service
    }

    /// The names of the signed headers, lower case, sorted, joined by `;`.
    #[inline]
    #[must_use]
    pub const fn signed_headers(&self) -> &'a str {
        self.signed_headers
    }

    /// The signature, in lower-case hex.
    #[inline]
    #[must_use]
    pub const fn signature(&self) -> &[u8; 64] {
        &self.signature
    }
}

/// `<id>/<yyyymmdd>/<region>/<service>/aws4_request`.
fn read_credential(text: &str) -> Result<(&str, [u8; 8], &str, &str), VerifyError> {
    let mut parts = text.split('/');
    let (Some(key), Some(day), Some(region), Some(service), Some("aws4_request"), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return Err(VerifyError::Malformed);
    };
    let graphic = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic());
    if !graphic(key) || !graphic(region) || !graphic(service) {
        return Err(VerifyError::Malformed);
    }
    if key.len() > ACCESS_KEY_MAX {
        return Err(VerifyError::TooLarge);
    }
    let date: [u8; 8] = day
        .as_bytes()
        .try_into()
        .map_err(|_| VerifyError::Malformed)?;
    if !date.iter().all(u8::is_ascii_digit) {
        return Err(VerifyError::Malformed);
    }
    Ok((key, date, region, service))
}

/// Lower-case header names, sorted, each once, at most [`HEADERS_MAX`].
fn read_signed_headers(text: &str) -> Result<&str, VerifyError> {
    let name_byte = |b: u8| {
        (b.is_ascii_alphanumeric() && !b.is_ascii_uppercase()) || b"!#$%&'*+-.^_`|~".contains(&b)
    };
    let mut before: Option<&str> = None;
    for (n, name) in text.split(';').enumerate() {
        if name.is_empty() || !name.bytes().all(name_byte) || before.is_some_and(|b| b >= name) {
            return Err(VerifyError::Malformed);
        }
        if n == HEADERS_MAX {
            return Err(VerifyError::TooLarge);
        }
        before = Some(name);
    }
    Ok(text)
}

/// Exactly 64 lower-case hex digits.
fn read_signature(text: &str) -> Result<[u8; 64], VerifyError> {
    let sig: [u8; 64] = text
        .as_bytes()
        .try_into()
        .map_err(|_| VerifyError::Malformed)?;
    if sig.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(sig)
    } else {
        Err(VerifyError::Malformed)
    }
}

#[cfg(test)]
#[path = "claim_tests.rs"]
mod tests;
