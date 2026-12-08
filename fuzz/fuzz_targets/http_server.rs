// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! The in-tree object server on the simulator, sent requests the fuzzer
//! writes: objects with a query of its own (`response-*`, `versionId`,
//! `partNumber`, `tagging`), conditional and range headers with its
//! values, and the XML bodies the server reads (a batch delete, a
//! `Tagging` document, a multipart completion), or bytes of its own.
//! Never a panic; every request that is whole is answered, and every
//! answer is HTTP with a status the server gives; a refusal is an error
//! document whose code goes with its status, and 304 and 412 come only
//! with a condition, 206 and 416 only with a range or a part; a value
//! read back is inside the request: an override's header, the key a
//! document names (escaped by the server, unescaped by its own reader),
//! a key a batch delete refuses, which is one the request named; and
//! tags put are given back as put.
//!
//! The server's own reader and writer of XML text and its reader of dates
//! are compiled from their source files and fed the input directly as
//! well: text unescaped is never longer, text the server escapes reads
//! back, and a date read writes back.
//!
//! The server reads words the fuzzer would take long to spell; `0xff` and
//! the byte after it stand for one of them (`WORDS`).

use libfuzzer_sys::fuzz_target;
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::head::parse_response;
use longshore_http_client::server::{Server, ServerConfig};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

// Compiled straight from their source files: both are private to the
// server, and neither needs anything else of it. What they give their
// parent module is passed on.
#[path = "../../crates/longshore_http_client/src/server/"]
mod server {
    mod dates;
    mod xml;

    pub fn unescape(raw: &[u8], out: &mut [u8]) -> Option<usize> {
        xml::unescape(raw, out)
    }

    pub fn reference(b: u8) -> Option<&'static [u8]> {
        xml::reference(b)
    }

    pub fn imf_fixdate(v: &[u8]) -> Option<i64> {
        dates::imf_fixdate(v)
    }
}

const MS: u64 = 1_000_000;
const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 80)), 80);
const BUF: u32 = 16 * 1024;
// Socket 0 listens, 1 is the server's connection, 2 the client's.
const SOCK: Sock = Sock::new(2);
// Buffers: the server's head and body, then the client's.
const TX: BufId = BufId::new(2);
const RX: BufId = BufId::new(3);
const LIMITS: Limits = Limits::BASE
    .with_sockets_max(3)
    .with_buffers(4)
    .with_buffer_size(BUF)
    .with_ops_max(8);
const SERVER_AT: u64 = 1 << 40;
const CONNECT: u64 = 3 << 40;
const SEND: u64 = CONNECT + 1;
const RECV: u64 = CONNECT + 2;
const CLOSE: u64 = CONNECT + 3;
const HEARTBEAT: u64 = 1 << 50;
/// Ticks a hang-up is given; it takes a few.
const TICKS: u32 = 2_000;
/// Heartbeats an exchange may go without anything moving before it is
/// given up: a whole request is answered within one.
const IDLE: u32 = 4;
const OBJECT: &[u8] = b"the bytes of object a, a few dozen of them";

/// The codes of the server's error documents, each with its status.
const CODES: [(&str, u16); 17] = [
    ("NoSuchKey", 404),
    ("NoSuchUpload", 404),
    ("NoSuchPart", 404),
    ("MetadataTooLarge", 400),
    ("BadDigest", 400),
    ("MalformedXML", 400),
    ("AccessDenied", 403),
    ("InvalidAccessKeyId", 403),
    ("PreconditionFailed", 412),
    ("InvalidArgument", 400),
    ("InvalidRequest", 400),
    ("InvalidTag", 400),
    ("InvalidPartNumber", 416),
    ("InvalidRange", 416),
    ("UnsupportedOperation", 405),
    ("InvalidPart", 400),
    ("EntityTooLarge", 400),
];
/// Every status the server answers with.
/// Every status the server answers with; 500 for an object assembled
/// from parts that is larger than a buffer.
const STATUSES: [u16; 12] = [200, 204, 206, 304, 400, 403, 404, 405, 412, 416, 500, 507];
/// The `response-*` parameters, and the header each sets.
const OVERRIDES: [(&[u8], &str); 6] = [
    (b"response-content-type", "content-type"),
    (b"response-content-language", "content-language"),
    (b"response-expires", "expires"),
    (b"response-cache-control", "cache-control"),
    (b"response-content-disposition", "content-disposition"),
    (b"response-content-encoding", "content-encoding"),
];
const CONDITIONS: [&str; 4] = [
    "if-match",
    "if-none-match",
    "if-modified-since",
    "if-unmodified-since",
];
/// Headers a request may carry with a value of the fuzzer's.
const OTHERS: [&str; 8] = [
    "x-amz-checksum-crc64nvme",
    "x-amz-copy-source",
    "x-amz-metadata-directive",
    "x-amz-meta-x",
    "content-type",
    "x-amz-expected-bucket-owner",
    "authorization",
    "x-amz-checksum-mode",
];
const METHODS: [&str; 5] = ["GET", "HEAD", "PUT", "DELETE", "POST"];
/// Words the server reads, which `0xff` and an index stand for in the
/// input: what the fuzzer would take long to spell.
const WORDS: [&[u8]; 20] = [
    b"deny/",
    b"&amp;",
    b"&#x",
    b"response-content-type=",
    b"response-expires=",
    b"versionId=sim-v1",
    b"partNumber=1",
    b"tagging",
    b"uploadId=",
    b"</Key><Key>",
    b"<PartNumber>1",
    b"<ETag>&quot;",
    b"</Part>",
    b"<ChecksumCRC64NVME>",
    b"<Tag>",
    b"bytes=",
    b"W/\"",
    b"Wed, 21 Oct 2015 07:28:00 GMT",
    b"&#",
    b"&quot;",
];

/// `raw` with each `0xff` and the byte after it replaced by a word.
fn expand(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut at = 0;
    while let Some(b) = raw.get(at) {
        match (b, raw.get(at + 1)) {
            (0xff, Some(k)) => {
                out.extend_from_slice(WORDS[usize::from(*k) % WORDS.len()]);
                at += 2;
            }
            _ => {
                out.push(*b);
                at += 1;
            }
        }
    }
    out
}

/// The fuzzer's bytes, taken as they are asked for; empty once used up.
struct Input<'a>(&'a [u8]);

impl Input<'_> {
    fn byte(&mut self) -> u8 {
        let (b, rest) = self.0.split_first().map_or((0, &[][..]), |(b, r)| (*b, r));
        self.0 = rest;
        b
    }

    /// A length, then that many bytes, expanded; `wide` reads a two-byte
    /// length.
    fn bytes(&mut self, wide: bool) -> Vec<u8> {
        let mut len = usize::from(self.byte());
        if wide {
            len = len << 8 | usize::from(self.byte());
        }
        let (taken, rest) = self.0.split_at(len.min(self.0.len()));
        self.0 = rest;
        expand(taken)
    }
}

/// A request, as written and as sent.
struct Asked {
    method: &'static str,
    target: Vec<u8>,
    headers: Vec<(&'static str, Vec<u8>)>,
    body: Vec<u8>,
    /// The fuzzer's bytes, sent as they are.
    raw: Option<Vec<u8>>,
}

impl Asked {
    fn header(&self, name: &str) -> Option<&[u8]> {
        self.headers
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| &v[..])
    }

    fn bytes(&self) -> Vec<u8> {
        if let Some(raw) = &self.raw {
            return raw.clone();
        }
        let mut r = format!("{} ", self.method).into_bytes();
        r.extend_from_slice(&self.target);
        r.extend_from_slice(b" HTTP/1.1\r\nHost: objects.test\r\n");
        for (name, value) in &self.headers {
            r.extend_from_slice(format!("{name}: ").as_bytes());
            r.extend_from_slice(value);
            r.extend_from_slice(b"\r\n");
        }
        if !self.body.is_empty() || matches!(self.method, "PUT" | "POST") {
            r.extend_from_slice(format!("Content-Length: {}\r\n", self.body.len()).as_bytes());
        }
        r.extend_from_slice(b"\r\n");
        r.extend_from_slice(&self.body);
        r
    }
}

/// Bytes that cannot be in a request line or a header value, replaced.
fn clean(mut v: Vec<u8>, space: bool) -> Vec<u8> {
    for b in &mut v {
        if matches!(*b, b'\r' | b'\n') || space && *b == b' ' {
            *b = b'_';
        }
    }
    v
}

/// `open`, the fuzzer's bytes and `close`.
fn wrapped(open: &[u8], inner: Vec<u8>, close: &[u8]) -> Vec<u8> {
    [open, &inner, close].concat()
}

/// The next request the input writes. `upload` is the last upload id
/// the server gave, `etag` the tag of object `a` as stored.
fn ask(input: &mut Input, upload: &[u8], etag: &[u8]) -> Asked {
    let b = input.byte();
    let mut a = Asked {
        method: METHODS[usize::from(b) % METHODS.len()],
        target: Vec::new(),
        headers: Vec::new(),
        body: Vec::new(),
        raw: None,
    };
    let kind = b / 5 % 8;
    let wrap = b >= 128;
    let query = clean(input.bytes(false), true);
    a.target = match kind {
        0 if query.is_empty() => b"/a".to_vec(),
        0 => [&b"/a?"[..], &query].concat(),
        1 => [&b"/"[..], &query].concat(),
        2 => b"/?delete=".to_vec(),
        3 => b"/a?tagging".to_vec(),
        4 => b"/a?uploads=".to_vec(),
        5 => [&b"/a?uploadId="[..], upload].concat(),
        6 => [&b"/a?partNumber="[..], &query, b"&uploadId=", upload].concat(),
        _ => {
            a.raw = Some(input.bytes(true));
            return a;
        }
    };
    match kind {
        2 | 4 | 5 => a.method = "POST",
        6 => a.method = "PUT",
        _ => {}
    }
    headers(input, &mut a, etag);
    let body = input.bytes(true);
    a.body = match kind {
        2 if wrap => wrapped(b"<Delete><Object><Key>", body, b"</Key></Object></Delete>"),
        3 if wrap => wrapped(b"<Tagging><TagSet>", body, b"</TagSet></Tagging>"),
        5 if wrap => wrapped(
            b"<CompleteMultipartUpload><Part><PartNumber>",
            body,
            b"</Part></CompleteMultipartUpload>",
        ),
        _ => body,
    };
    a
}

/// The headers the input asks for, one bit each.
fn headers(input: &mut Input, a: &mut Asked, etag: &[u8]) {
    let mask = input.byte();
    for (bit, name) in CONDITIONS.iter().enumerate() {
        if mask & 1 << bit != 0 {
            a.headers.push((name, clean(input.bytes(false), false)));
        }
    }
    if mask & 1 << 4 != 0 {
        a.headers.push(("if-match", etag.to_vec()));
    }
    if mask & 1 << 5 != 0 {
        a.headers.push(("range", clean(input.bytes(false), false)));
    }
    if mask & 1 << 6 != 0 {
        a.headers.push(("connection", b"close".to_vec()));
    }
    if mask & 1 << 7 != 0 {
        let name = OTHERS[usize::from(input.byte()) % OTHERS.len()];
        a.headers.push((name, clean(input.bytes(false), false)));
    }
}

/// An answer, whole: its status, and its head and body in `bytes`.
struct Answer {
    status: u16,
    head_len: usize,
    bytes: Vec<u8>,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&[u8]> {
        let head = parse_response(&self.bytes, BUF as usize).ok()??;
        head.fields().header(&self.bytes, name)
    }

    fn body(&self) -> &[u8] {
        &self.bytes[self.head_len..]
    }
}

/// What lies between `open` and `close` in `text`, each time.
fn between<'a>(text: &'a [u8], open: &'a [u8], close: &'a [u8]) -> Vec<&'a [u8]> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = find(rest, open) {
        let inner = &rest[at + open.len()..];
        let Some(end) = find(inner, close) else { break };
        found.push(&inner[..end]);
        rest = &inner[end + close.len()..];
    }
    found
}

fn find(text: &[u8], needle: &[u8]) -> Option<usize> {
    text.windows(needle.len()).position(|w| w == needle)
}

#[path = "http_server/readers.rs"]
mod readers;
#[path = "http_server/world.rs"]
mod world;
use readers::{dates, unescape, xml};
use world::World;

fuzz_target!(|data: &[u8]| {
    xml(data);
    dates(data);
    let mut w = World::new(data.first().is_some_and(|b| b & 1 == 1));
    let mut input = Input(data.get(1..).unwrap_or_default());
    for _ in 0..8 {
        if input.0.is_empty() {
            break;
        }
        let a = ask(&mut input, &w.upload, &w.etag);
        w.check(&a);
    }
});
