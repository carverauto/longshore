// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the tests share: an object described by every header the origin
//! keeps, and the rounds of reads each mode is held to.

use crate::front::body;
use crate::judge::{first_line, same_answer, Via};
use crate::twin::{Answer, Ask, Pair, Twin};

/// Every header S3 keeps with an object and serves it with that the
/// in-tree origin keeps too: its content headers, user metadata, storage
/// class and redirect.
pub const META: &str = "Content-Type: text/csv\r\n\
Cache-Control: max-age=60, private\r\n\
Content-Disposition: attachment; filename=\"a b.csv\"\r\n\
Content-Encoding: identity\r\n\
Content-Language: de-CH\r\n\
Expires: Thu, 01 Dec 2034 16:00:00 GMT\r\n\
x-amz-meta-alpha: one\r\n\
x-amz-meta-beta: two words\r\n\
x-amz-storage-class: STANDARD_IA\r\n\
x-amz-website-redirect-location: /elsewhere.html\r\n";

/// The bytes of an object of `len` bytes.
pub fn bytes(len: usize) -> Vec<u8> {
    body(7, len)
}

/// A twin with `key` of `len` bytes at both origins, put with `headers`.
pub fn seeded(mut t: Twin, key: &str, headers: &str, len: usize) -> Twin {
    let _: Answer = t.seed(key, headers, &bytes(len));
    t
}

/// The key `name` under `prefix`.
pub fn key(prefix: &str, name: &str) -> String {
    format!("{prefix}{name}")
}

/// How a read of a key under `prefix` is answered by the cache: from its
/// tiers, unless the key is under no rule.
pub fn via(prefix: &str) -> Via {
    if prefix == "raw/" {
        Via::Relay
    } else {
        Via::Tier
    }
}

/// Send `ask` both ways and hold the answers to each other.
pub fn agree(t: &mut Twin, what: &str, ask: &Ask<'_>, via: Via) -> Pair {
    let pair = t.both(ask);
    same_answer(what, &pair, via, ask.method == "HEAD");
    pair
}

/// A GET, a GET again, a HEAD, and a GET with `headers`, each held to
/// the origin's: a miss, then hits.
pub fn rounds(t: &mut Twin, key: &str, headers: &str, via: Via) {
    for (n, ask) in [
        Ask::get(key, headers),
        Ask::get(key, headers),
        Ask::head(key, headers),
        Ask::head(key, headers),
        Ask::get(key, headers),
    ]
    .iter()
    .enumerate()
    {
        let what = format!("read {n} of {key} ({})", headers.replace("\r\n", "; "));
        let _: Pair = agree(t, &what, ask, via);
    }
}

/// Whether every request the origin heard while the cache answered
/// `pair` carries every one of `lines` (`name: value`, as sent), and the
/// heads that did not.
pub fn carried_by_all(pair: &Pair, lines: &[&str]) -> Vec<String> {
    let lower: Vec<String> = lines.iter().map(|l| l.to_ascii_lowercase()).collect();
    pair.heard_all
        .iter()
        .filter(|h| {
            let text = String::from_utf8_lossy(h).to_ascii_lowercase();
            !lower.iter().all(|l| text.contains(&format!("\r\n{l}\r\n")))
        })
        .map(|h| first_line(h))
        .collect()
}
