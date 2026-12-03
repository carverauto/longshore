// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a read relayed without caching names to the origin besides its
//! headers: the client's query, and the bytes of a block.

use crate::fill::judge::Asked;
use longshore_http_client::head::parse_request;
use longshore_s3::s3::SubmitError;
use longshore_s3::sigv4::verify::QUERY_TEXT_MAX;

/// The most bytes of `bytes=<first>-<last>`.
pub(super) const RANGE_MOST: usize = 6 + 2 * 20 + 1;

/// The query of the client's request in `head`, as it wrote it, into
/// `out`: its length. Without a part's number, for the fetch of a block,
/// which names the block's bytes of the object instead.
pub(super) fn client_query(
    head: &[u8],
    head_max: u32,
    block: bool,
    out: &mut [u8; QUERY_TEXT_MAX],
) -> Result<usize, SubmitError> {
    let parsed = parse_request(head, head_max as usize).ok().flatten();
    let target = parsed.ok_or(SubmitError::BadKey)?.target(head);
    let query = target
        .iter()
        .position(|b| *b == b'?')
        .map_or(&[][..], |at| &target[at + 1..]);
    let mut n = 0;
    for pair in query.split(|b| *b == b'&') {
        let name = pair.split(|b| *b == b'=').next().unwrap_or_default();
        if pair.is_empty() || (block && name == b"partNumber") {
            continue;
        }
        let sep: &[u8] = if n == 0 { b"" } else { b"&" };
        let room = out.get_mut(n..n + sep.len() + pair.len());
        let room = room.ok_or(SubmitError::TooLarge)?;
        room[..sep.len()].copy_from_slice(sep);
        room[sep.len()..].copy_from_slice(pair);
        n += sep.len() + pair.len();
    }
    Ok(n)
}

/// `bytes=<first>-<last>` of the block `asked`, in `out`.
pub(super) fn range_of(asked: Asked, out: &mut [u8; RANGE_MOST]) -> &str {
    let last = asked.first + u64::from(asked.len) - 1;
    let mut digits = [0u8; 20];
    let mut n = 0;
    for part in [
        &b"bytes="[..],
        crate::answer::decimal(asked.first, &mut digits),
    ] {
        out[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    out[n] = b'-';
    n += 1;
    let tail = crate::answer::decimal(last, &mut digits);
    out[n..n + tail.len()].copy_from_slice(tail);
    n += tail.len();
    core::str::from_utf8(&out[..n]).unwrap_or_default()
}
