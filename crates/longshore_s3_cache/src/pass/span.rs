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
/// describes: if it is an object's bytes of more than a `block` (one
/// byte, for a `GetPart`), or none.
pub(super) fn described(
    answer: &Answer,
    r: Read,
    block: u64,
) -> Option<(ReadStatus, u64, u64, u64)> {
    let length = answer.content_length().filter(|n| *n > block);
    match (r.said_status, length, answer.content_range()) {
        // A `GetPart`'s first byte: the part has `size` bytes, and is
        // answered whole unless the client asked for a range.
        (206, _, Some(range)) if r.get_part => range
            .size()
            .filter(|size| (range.first(), range.last()) == (0, 0) && *size > 0)
            .map(|size| (ReadStatus::Ok, 0, size - 1, size)),
        _ if r.get_part => None,
        (200, Some(len), None) => Some((ReadStatus::Ok, 0, len - 1, len)),
        (206, Some(len), Some(range)) => range
            .size()
            .filter(|_| range.last() - range.first() + 1 == len)
            .map(|size| (ReadStatus::Partial, range.first(), range.last(), size)),
        _ => None,
    }
}
