// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The canonical path and query of a received target, rebuilt in fixed
//! buffers: each part percent-decoded once and encoded again by SigV4's
//! rules, so that a target sent with more or fewer escapes than a signer
//! writes reads as the request that was signed, and none is encoded twice
//! (S3's form).

use super::VerifyError;
use crate::sigv4::{uri_encode, QUERY_MAX};

/// Longest canonical path, in bytes once encoded.
pub const URI_MAX: usize = 4096;
/// Longest canonical query, its names and values encoded, in bytes.
pub const QUERY_TEXT_MAX: usize = 4096;

/// The query parameters that make a request presigned, by SigV4 or SigV2.
const PRESIGNED: [&[u8]; 4] = [
    b"X-Amz-Signature",
    b"X-Amz-Credential",
    b"X-Amz-Algorithm",
    b"AWSAccessKeyId",
];

/// The path and the query of a target, the `?` between them dropped.
pub(super) fn split_target(target: &[u8]) -> (&[u8], &[u8]) {
    match target.iter().position(|b| *b == b'?') {
        Some(at) => (&target[..at], &target[at + 1..]),
        None => (target, &[]),
    }
}

/// Whether a query carries a presigned request's signature.
pub(super) fn presigned(query: &[u8]) -> bool {
    query.split(|b| *b == b'&').any(|piece| {
        let name = piece.split(|b| *b == b'=').next().unwrap_or(piece);
        PRESIGNED.iter().any(|p| p.eq_ignore_ascii_case(name))
    })
}

fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// `input` percent-decoded and encoded again into `out`, `/` kept unless
/// `encode_slash`. Returns the length written.
pub(super) fn recode(
    input: &[u8],
    encode_slash: bool,
    out: &mut [u8],
) -> Result<usize, VerifyError> {
    let (mut n, mut at) = (0, 0);
    while let Some(&b) = input.get(at) {
        let byte = if b == b'%' {
            let pair = input.get(at + 1..at + 3).ok_or(VerifyError::Malformed)?;
            let (hi, lo) = (hex_digit(pair[0]), hex_digit(pair[1]));
            at += 3;
            hi.zip(lo)
                .map(|(h, l)| h << 4 | l)
                .ok_or(VerifyError::Malformed)?
        } else {
            at += 1;
            b
        };
        let room = out.get_mut(n..).ok_or(VerifyError::TooLarge)?;
        n += uri_encode(&[byte], encode_slash, room).ok_or(VerifyError::TooLarge)?;
    }
    Ok(n)
}

/// The canonical path of a target's path, into `out`.
pub(super) fn path<'b>(raw: &[u8], out: &'b mut [u8; URI_MAX]) -> Result<&'b str, VerifyError> {
    if raw.first() != Some(&b'/') {
        return Err(VerifyError::Malformed);
    }
    let n = recode(raw, false, out)?;
    ascii(&out[..n])
}

/// The canonical pairs of a raw query, in the order they came (the signer
/// sorts them), their text in `text`. A piece with no `=` is a name with
/// an empty value; empty pieces are skipped. Returns how many there are.
pub(crate) fn query<'b>(
    raw: &[u8],
    text: &'b mut [u8; QUERY_TEXT_MAX],
    pairs: &mut [(&'b str, &'b str); QUERY_MAX],
) -> Result<usize, VerifyError> {
    // Where each name and value lies in `text`: start, end of the name, end.
    let mut spans = [(0usize, 0usize, 0usize); QUERY_MAX];
    let (mut count, mut at) = (0, 0);
    for piece in raw.split(|b| *b == b'&').filter(|p| !p.is_empty()) {
        let span = spans.get_mut(count).ok_or(VerifyError::TooLarge)?;
        let (name, value) = match piece.iter().position(|b| *b == b'=') {
            Some(eq) => (&piece[..eq], &piece[eq + 1..]),
            None => (piece, &[][..]),
        };
        let start = at;
        at += recode(name, true, &mut text[at..])?;
        let mid = at;
        at += recode(value, true, &mut text[at..])?;
        *span = (start, mid, at);
        count += 1;
    }
    let written: &'b [u8] = text;
    for (pair, (start, mid, end)) in pairs.iter_mut().zip(&spans[..count]) {
        *pair = (ascii(&written[*start..*mid])?, ascii(&written[*mid..*end])?);
    }
    Ok(count)
}

/// What [`uri_encode`] wrote, as text: it writes only ASCII.
fn ascii(bytes: &[u8]) -> Result<&str, VerifyError> {
    core::str::from_utf8(bytes).map_err(|_| VerifyError::Malformed)
}
