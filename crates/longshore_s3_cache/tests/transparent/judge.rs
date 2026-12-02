// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What may differ between the origin's answer and the cache's, and what
//! may not: the status, every header line in order but the lines of one
//! connection, and the body byte for byte; and, of a request the cache
//! relays, every end-to-end header the client sent.

use crate::twin::{Answer, Pair};

/// Lines of one connection: never compared.
const HOP: [&str; 4] = [
    "connection",
    "keep-alive",
    "transfer-encoding",
    "content-length",
];
/// Lines of one response: an answer from the cache's tiers may carry its
/// own or none.
const OWN: [&str; 4] = ["date", "server", "x-amz-request-id", "x-amz-id-2"];
/// Lines of one request, compared by value nowhere: their place is.
const IDS: [&str; 2] = ["x-amz-request-id", "x-amz-id-2"];
/// Request headers the cache signs or works out anew.
const RESIGNED: [&str; 6] = [
    "authorization",
    "x-amz-date",
    "x-amz-content-sha256",
    "x-amz-security-token",
    "host",
    "content-length",
];
/// Request headers of one hop.
const HOP_REQUEST: [&str; 8] = [
    "connection",
    "keep-alive",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "proxy-authorization",
    "proxy-connection",
];

/// How the cache came by its answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Via {
    /// From its tiers, or a fill of them: the response's own lines may
    /// differ.
    Tier,
    /// The origin's answer to the request, passed on.
    Relay,
}

/// The lines of `a` that must agree, as compared. A HEAD's
/// `Content-Length` is the object's size, and so compared.
fn kept(a: &Answer, via: Via, head: bool) -> Vec<(String, String)> {
    a.lines
        .iter()
        .filter(|(n, _)| !(HOP.contains(&n.as_str()) && !(head && n == "content-length")))
        .filter(|(n, _)| via == Via::Relay || !OWN.contains(&n.as_str()))
        .map(|(n, v)| {
            let v = if IDS.contains(&n.as_str()) {
                "<id>".to_string()
            } else {
                v.clone()
            };
            (n.clone(), v)
        })
        .collect()
}

/// Every way the cache's answer differs from the origin's, in words.
/// `Accept-Ranges: bytes`, which S3 sends on every read and the in-tree
/// origin never does, is not held against the cache.
pub fn answer_differences(pair: &Pair, via: Via, head: bool) -> Vec<String> {
    let (d, c) = (&pair.direct, &pair.cached);
    let mut out = Vec::new();
    if d.status != c.status {
        out.push(format!("status: origin {}, cache {}", d.status, c.status));
    }
    // The order of lines of different names means nothing (RFC 9110,
    // 5.3); that of lines of one name does, and a stable sort keeps it.
    let mut want = kept(d, via, head);
    let mut got = kept(c, via, head);
    want.sort_by(|a, b| a.0.cmp(&b.0));
    got.sort_by(|a, b| a.0.cmp(&b.0));
    if d.line("accept-ranges").is_none() {
        got.retain(|(n, v)| !(n == "accept-ranges" && v == "bytes"));
    }
    if want != got {
        out.push(format!(
            "header lines differ:\n  origin: {}\n  cache:  {}",
            show(&want),
            show(&got)
        ));
    }
    if d.body != c.body {
        out.push(format!(
            "body differs: origin {} bytes {:?}, cache {} bytes {:?}",
            d.body.len(),
            preview(&d.body),
            c.body.len(),
            preview(&c.body)
        ));
    }
    out
}

fn show(lines: &[(String, String)]) -> String {
    let all: Vec<String> = lines.iter().map(|(n, v)| format!("{n}: {v}")).collect();
    all.join(" | ")
}

fn preview(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(&body[..body.len().min(160)]);
    if text.chars().all(|c| !c.is_control() || c == '\n') {
        text.into_owned()
    } else {
        format!("<{} binary bytes>", body.len())
    }
}

/// The end-to-end header lines of a request head, names in lower case.
fn sent(head: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(head);
    text.split("\r\n")
        .skip(1)
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.to_ascii_lowercase(), v.trim().to_string()))
        .filter(|(n, _)| !RESIGNED.contains(&n.as_str()) && !HOP_REQUEST.contains(&n.as_str()))
        .collect()
}

/// Every end-to-end header the client sent that did not reach the
/// origin through the cache as it was sent, in words; and the headers
/// the cache added, which are listed, not held against it.
pub fn request_differences(pair: &Pair) -> (Vec<String>, Vec<String>) {
    let Some(direct) = &pair.heard_direct else {
        return (
            vec!["the origin heard nothing of the direct request".into()],
            vec![],
        );
    };
    let Some(cached) = &pair.heard_cached else {
        let all: Vec<String> = pair.heard_all.iter().map(|h| first_line(h)).collect();
        return (
            vec![format!(
                "the request never reached the origin; it heard {all:?}"
            )],
            vec![],
        );
    };
    let (want, got) = (sent(direct), sent(cached));
    let missing = want
        .iter()
        .filter(|l| !got.contains(l))
        .map(|(n, v)| format!("lost on the way: {n}: {v}"))
        .collect();
    let added = got
        .iter()
        .filter(|l| !want.contains(l))
        .map(|(n, v)| format!("added by the cache: {n}: {v}"))
        .collect();
    (missing, added)
}

/// The request line of `head`.
pub fn first_line(head: &[u8]) -> String {
    let line = head.split(|b| *b == b'\r').next().unwrap_or_default();
    String::from_utf8_lossy(line).into_owned()
}

/// Hold the cache's answer to the origin's: a failure names every
/// difference, and the request.
pub fn same_answer(what: &str, pair: &Pair, via: Via, head: bool) {
    let diffs = answer_differences(pair, via, head);
    assert!(diffs.is_empty(), "{what}:\n{}", diffs.join("\n"));
}

/// The same, and every end-to-end header the client sent reached the
/// origin.
pub fn same_relay(what: &str, pair: &Pair) {
    let mut diffs = answer_differences(pair, Via::Relay, false);
    let (missing, added) = request_differences(pair);
    diffs.extend(missing);
    assert!(
        diffs.is_empty(),
        "{what}:\n{}\n(cache's additions: {added:?})",
        diffs.join("\n")
    );
}
