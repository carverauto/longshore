// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The bucket and key a target's path names, and the key decoded.

use super::RequestError;

/// The longest name a bucket has.
const BUCKET_MOST: usize = 63;

/// The origin `path` is for, and its key as the path carries it (still
/// encoded). Virtual-hosted if the labels of `host` before one of its
/// dots name a bucket `origins` knows, the shortest first, so that a
/// bucket whose name has dots is found too; path-style if not, the
/// path's first segment the bucket. None if neither names a bucket
/// `origins` knows.
///
/// A host is case-insensitive: its labels are given to `origins` in
/// lower case. A host that is an address, IPv4 or IPv6, names no bucket.
pub(super) fn locate<'a, F>(
    path: &'a [u8],
    host: Option<&[u8]>,
    origins: &F,
) -> Option<(u16, &'a [u8])>
where
    F: Fn(&[u8]) -> Option<u16>,
{
    // The path starts with its `/`.
    let rest = path.get(1..)?;
    if let Some(origin) = host.and_then(|host| hosted(host, origins)) {
        return Some((origin, rest));
    }
    let slash = rest.iter().position(|b| *b == b'/');
    let bucket = &rest[..slash.unwrap_or(rest.len())];
    let key = slash.map_or(&rest[rest.len()..], |s| &rest[s + 1..]);
    if bucket.is_empty() {
        return None;
    }
    Some((origins(bucket)?, key))
}

/// The origin of the bucket `host` names, if it names one.
fn hosted<F>(host: &[u8], origins: &F) -> Option<u16>
where
    F: Fn(&[u8]) -> Option<u16>,
{
    if host.first() == Some(&b'[') {
        return None;
    }
    let name = &host[..host.iter().position(|b| *b == b':').unwrap_or(host.len())];
    if name.iter().all(|b| b.is_ascii_digit() || *b == b'.') {
        return None;
    }
    let mut lower = [0u8; BUCKET_MOST];
    let dots = name.iter().enumerate().filter(|(_, b)| **b == b'.');
    for (dot, _) in dots.take_while(|(dot, _)| *dot <= BUCKET_MOST) {
        if dot == 0 {
            continue;
        }
        let label = &mut lower[..dot];
        label.copy_from_slice(&name[..dot]);
        label.make_ascii_lowercase();
        if let Some(origin) = origins(label) {
            return Some(origin);
        }
    }
    None
}

/// Percent-decode `raw` into `out`: its length. A key that does not fit
/// `out` is too long; a `%` not followed by two hexadecimal digits, and
/// bytes that are not UTF-8 once decoded, are a bad key. A `+` is
/// itself: it means a space only in a form's query, not in a path.
pub(super) fn decode(raw: &[u8], out: &mut [u8]) -> Result<usize, RequestError> {
    let (mut at, mut n) = (0, 0);
    while at < raw.len() {
        let byte = if raw[at] == b'%' {
            let hex = raw.get(at + 1..at + 3).ok_or(RequestError::BadKey)?;
            at += 3;
            (nibble(hex[0]).ok_or(RequestError::BadKey)? << 4)
                | nibble(hex[1]).ok_or(RequestError::BadKey)?
        } else {
            at += 1;
            raw[at - 1]
        };
        *out.get_mut(n).ok_or(RequestError::KeyTooLong)? = byte;
        n += 1;
    }
    match core::str::from_utf8(&out[..n]) {
        Ok(_) => Ok(n),
        Err(_) => Err(RequestError::BadKey),
    }
}

/// The value of a hexadecimal digit.
fn nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
