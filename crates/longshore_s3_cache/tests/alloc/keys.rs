// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Nothing is allocated after a key table is made: requests are verified
//! and their keys' grants looked up, and the key file is reread, changed,
//! broken and mended, under the guard.

use longshore_common::io::alloc_guard::sealed;
use longshore_common::io::{Completions, Io, Limits, Op, Token};
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::head::parse_request;
use longshore_s3::sigv4::{authorization, Request, Scope, UNSIGNED_PAYLOAD};
use longshore_s3::time::amz_date;
use longshore_s3_cache::keys::{Keys, KeysConfig, KeysSizes, Refusal};

const REGION: &str = "us-test-1";
const MS: u64 = 1_000_000;
const TOKEN: u64 = 1 << 40;
const HEARTBEAT: u64 = 1 << 41;
const ID: &str = "AKIDREADER";
const SECRET: &str = "secret-of-the-reader/0123456789+abcdefghij";
const FILE: &[u8] = b"AKIDREADER secret-of-the-reader/0123456789+abcdefghij 0:r: 0:-:private/\n\
AKIDOTHER secret-of-another-key 0:rw:\n";
const SHORTER: &[u8] = b"AKIDREADER secret-of-the-reader/0123456789+abcdefghij 0:r:\n";

/// A head signed by the reader at `secs`.
#[cfg(test)]
fn signed(secs: u64) -> Vec<u8> {
    let date = amz_date(secs);
    let date_text = core::str::from_utf8(&date).unwrap();
    let headers = [
        ("host", "cache.test"),
        ("x-amz-date", date_text),
        ("x-amz-content-sha256", UNSIGNED_PAYLOAD),
    ];
    let req = Request::new("GET", "/b/k", &[], &headers, UNSIGNED_PAYLOAD);
    let mut out = [0u8; 1024];
    let scope = Scope::new(ID, SECRET, REGION, "s3", &date);
    let n = authorization(&req, &scope, &mut out).unwrap();
    let auth = core::str::from_utf8(&out[..n]).unwrap();
    format!(
        "GET /b/k HTTP/1.1\r\nHost: cache.test\r\nx-amz-date: {date_text}\r\n\
         x-amz-content-sha256: {UNSIGNED_PAYLOAD}\r\nAuthorization: {auth}\r\n\r\n"
    )
    .into_bytes()
}

/// Run `ms` of virtual time, routing every completion and polling the
/// table.
#[cfg(test)]
fn run(io: &mut SimIo, keys: &mut Keys, out: &mut Completions, ms: u64) {
    let until = io.now_ns() + ms * MS;
    while io.now_ns() < until {
        io.tick(true, out).unwrap();
        while let Some(c) = out.pop() {
            if c.token().get() == HEARTBEAT {
                io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                    .unwrap();
            } else {
                assert!(keys.on_completion(io, c));
            }
        }
        let at = io.now_ns();
        keys.poll(io, at);
    }
}

#[test]
fn verifying_and_rereading_allocate_nothing() {
    let sizes = KeysSizes::new(4, 4)
        .with_reread_ns(100 * MS)
        .with_token_base(TOKEN)
        .with_file_max(4096);
    let (limits, config) = KeysConfig::plan(Limits::BASE, sizes).unwrap();
    let mut io = SimIo::new(limits.with_ops_max(limits.ops_max() + 1), 3, Faults::NONE);
    let file = io.register_file("/etc/cache/keys").unwrap();
    let mut keys = Keys::new(config, &limits, REGION, file);
    keys.load(FILE).unwrap();
    let mut out = Completions::new(8);
    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
        .unwrap();
    io.set_file(file, Some(FILE));
    let now = io.unix_secs();
    let good = signed(now);
    let stale = signed(now - 20 * 60);
    let verified = sealed(|| {
        let head = parse_request(&good, 4096).unwrap().unwrap();
        let old = parse_request(&stale, 4096).unwrap().unwrap();
        let mut seen = [false; 4];
        for _ in 0..20 {
            run(&mut io, &mut keys, &mut out, 30);
            let now_secs = io.unix_secs();
            let signer = keys.verify(&head, &good, now_secs).unwrap();
            seen[0] |= keys.allows(signer, 0, b"tables/t", false);
            seen[1] |= !keys.allows(signer, 0, b"private/t", false);
            seen[2] |= keys.verify(&old, &stale, now_secs) == Err(Refusal::Denied);
            seen[3] |= keys.audit().is_ok();
        }
        seen
    });
    assert_eq!(verified, [true; 4]);
    assert!(keys.counts().rereads() >= 3);

    // Changed, broken and mended under the guard: the contents are set
    // before it is sealed, since the simulator copies them.
    for (contents, keys_after) in [(SHORTER, 1), (&b"AKIDBROKEN"[..], 1), (FILE, 2)] {
        io.set_file(file, Some(contents));
        sealed(|| run(&mut io, &mut keys, &mut out, 150));
        assert_eq!(keys.len(), keys_after);
    }
    assert!(keys.counts().failures() >= 1);
    assert_eq!(keys.counts().changes(), 3);
}
