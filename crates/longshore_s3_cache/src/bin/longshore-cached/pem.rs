// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The certificates and key the cache serves TLS with, from PEM files:
//! each `-----BEGIN ...-----` block's base64 decoded to DER, in order.
//! Read once, at start.

/// The DER of each PEM block in `text`, in order. `None` if a block does
/// not end or its base64 does not read.
#[must_use]
pub fn blocks(text: &str) -> Option<Vec<Vec<u8>>> {
    let mut out = Vec::new();
    let mut body: Option<String> = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with("-----BEGIN ") {
            // A block that begins inside another: the other never ends.
            if body.replace(String::new()).is_some() {
                return None;
            }
        } else if line.starts_with("-----END ") {
            out.push(base64(&body.take()?)?);
        } else if let Some(b) = body.as_mut() {
            b.push_str(line);
        }
    }
    body.is_none().then_some(out)
}

/// `text`, standard base64 with padding, decoded.
fn base64(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(u32::from(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        }))
    };
    let bytes = text.trim_end_matches('=').as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for group in bytes.chunks(4) {
        let mut acc = 0u32;
        for (k, c) in group.iter().enumerate() {
            acc |= value(*c)? << (18 - 6 * k);
        }
        let take = match group.len() {
            4 => 3,
            3 => 2,
            2 => 1,
            _ => return None,
        };
        out.extend_from_slice(&acc.to_be_bytes()[1..=take]);
    }
    Some(out)
}

#[cfg(test)]
#[path = "pem_tests.rs"]
mod tests;
