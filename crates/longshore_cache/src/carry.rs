// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The headers of a client's write that go on to the origin with it:
//! every one but those of the hop to the cache and of its signature,
//! which the cache's own request to the origin sets (`heads::relayed`,
//! and what the origin's store sets itself: `options::is_reserved`).
//! Its content headers, user metadata, tagging, storage class, access
//! control, encryption, object lock, conditions and checksums among
//! them, as sent, in the order sent. A header sent on several lines goes
//! as one, its values joined by `", "`, which means the same.
//!
//! What cannot be carried whole is refused before anything is sent: a
//! value that is not text, or more than an `Options` holds (more than a
//! store takes in a request head).

use crate::heads;
use crate::refusal::Refusal;
use longshore_s3::options::{is_reserved, Options, OPTIONS_BYTES};

/// The headers of the request head `head` that go on to the origin.
pub(crate) fn options_of(head: &[u8]) -> Result<Options, Refusal> {
    let mut options = Options::new();
    let mut joined = [0u8; OPTIONS_BYTES];
    for (k, (name, _)) in heads::fields(head).enumerate() {
        let text = core::str::from_utf8(name).map_err(|_| Refusal::Bad)?;
        if !heads::relayed(name) || is_reserved(text) {
            continue;
        }
        let same = |(other, _): &(&[u8], &[u8])| other.eq_ignore_ascii_case(name);
        // Each name once, at its first line.
        if heads::fields(head).take(k).any(|line| same(&line)) {
            continue;
        }
        let mut len = 0;
        for (_, value) in heads::fields(head).filter(same) {
            let sep: &[u8] = if len == 0 { b"" } else { b", " };
            let end = len + sep.len() + value.len();
            let room = joined.get_mut(len..end).ok_or(Refusal::Bad)?;
            room[..sep.len()].copy_from_slice(sep);
            room[sep.len()..].copy_from_slice(value);
            len = end;
        }
        let value = core::str::from_utf8(&joined[..len]).map_err(|_| Refusal::Bad)?;
        options = options.header(text, value).ok_or(Refusal::Bad)?;
    }
    Ok(options)
}

#[cfg(test)]
#[path = "carry_tests.rs"]
mod tests;
