// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the answer that stands for a read's HEAD says its body is.

use crate::answer::ReadStatus;
use crate::conn::Read;
use longshore_s3::report::Answer;

/// The status, first and last byte, and the object's size that the
/// answer to the first request of the read `r`, relayed without caching,
/// describes, if it is an object's bytes (one byte of them, for a
/// `GetPart`); whether they are more than a block is weighed after.
pub(super) fn described(answer: &Answer, r: Read) -> Option<(ReadStatus, u64, u64, u64)> {
    let whole = |size: u64| {
        size.checked_sub(1)
            .map(|last| (ReadStatus::Ok, 0, last, size))
    };
    match (
        r.said_status,
        answer.content_length(),
        answer.content_range(),
    ) {
        // A `GetPart`'s first byte: the part has `size` bytes, and is
        // answered whole unless the client asked for a range.
        (206, _, Some(range)) if r.get_part => range
            .size()
            .filter(|_| (range.first(), range.last()) == (0, 0))
            .and_then(whole),
        _ if r.get_part => None,
        (200, Some(len), None) => whole(len),
        (206, Some(len), Some(range)) => range
            .size()
            .filter(|_| range.last() - range.first() + 1 == len)
            .map(|size| (ReadStatus::Partial, range.first(), range.last(), size)),
        _ => None,
    }
}
