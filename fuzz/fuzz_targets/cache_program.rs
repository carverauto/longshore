// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! What `longshore-cached` reads of its own, any bytes: its lines of the
//! file it is started with, and its PEM certificates and keys. Never a
//! panic, and a refusal is a `ProgramError` naming a line of the file or
//! the file as a whole. A program read is described back as lines that
//! read to the same program, and what it leaves for the cache's settings
//! is the file, line for line, with its own lines blanked. A PEM file
//! read gives one block for each that begins, each exactly its base64:
//! the payload written again from the bytes decoded, but for the bits a
//! last character carries past the bytes, which say nothing.
//!
//! `0xff` and the byte after it stand for a word the program reads
//! (`WORDS`), which the fuzzer would take long to spell.

use libfuzzer_sys::fuzz_target;
use std::fmt::Write;

// Compiled straight from their source files: the program's modules are
// a binary's, not a library's.
#[path = "../../crates/longshore_s3_cache/src/bin/longshore-cached/pem.rs"]
mod pem;
#[path = "../../crates/longshore_s3_cache/src/bin/longshore-cached/program.rs"]
mod program;

use program::{duration, Members, OriginPlan, Program};

const MS: u64 = 1_000_000;
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
/// Words the program reads, which `0xff` and an index stand for in the
/// input: what the fuzzer would take long to spell.
const WORDS: [&[u8]; 36] = [
    b"cached.",
    b" = ",
    b"\n",
    b"name",
    b"cores",
    b"pin",
    b"listen",
    b"port",
    b"bind",
    b"unix_dir",
    b"portable",
    b"no_delay",
    b"stop_timeout",
    b"leave_wait",
    b"nodes",
    b"cluster_name",
    b"cluster_port",
    b"nameservers",
    b"cluster_every",
    b"cluster_round",
    b"region",
    b"tls_cert",
    b"drives",
    b"origin.0.",
    b"origin.1.",
    b"bucket",
    b"host",
    b"path_style",
    b"address",
    b"true",
    b"18446744073709ms",
    b"10.0.0.5:9000",
    b"[::1]:53",
    b"-----BEGIN CERTIFICATE-----\n",
    b"-----END CERTIFICATE-----\n",
    b"aGk=",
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

/// A duration as a line gives it: `cached.cluster_every = 0` is read as
/// one nanosecond.
fn written(ns: u64) -> String {
    match ns {
        0 | 1 => "0".to_string(),
        _ => {
            assert_eq!(ns % MS, 0, "a duration no line gives");
            format!("{}ms", ns / MS)
        }
    }
}

fn joined<T: ToString>(items: &[T]) -> String {
    items
        .iter()
        .map(T::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The lines that give `p`.
fn describe(p: &Program) -> String {
    let mut s = String::new();
    let mut line = |name: &str, value: &str| {
        let _ = writeln!(s, "cached.{name} = {value}");
    };
    line("name", &p.name);
    line("cores", &p.cores.to_string());
    line("pin", &p.pin.map_or("none".to_string(), |c| c.to_string()));
    line("listen", &p.listen.to_string());
    line("port", &p.port.to_string());
    line("bind", &p.bind.to_string());
    line("portable", &p.portable.to_string());
    line("no_delay", &p.no_delay.to_string());
    line("stop_timeout", &written(p.stop_ns));
    line("cluster_every", &written(p.every_ns));
    line("cluster_round", &written(p.round_ns));
    line("region", &p.region);
    let given = [
        ("unix_dir", &p.unix_dir),
        ("keys_file", &p.keys_file),
        ("modes_file", &p.modes_file),
        ("tls_cert", &p.tls_cert),
        ("tls_key", &p.tls_key),
    ];
    for (name, value) in given {
        if let Some(v) = value {
            line(name, v);
        }
    }
    if !p.drives.is_empty() {
        line("drives", &p.drives.join(", "));
    }
    // What a node waits before it stops, unless it is what it would be.
    let derived = match p.members {
        Members::Alone => 0,
        _ => p.every_ns.saturating_add(p.round_ns),
    };
    if p.leave_ns != derived {
        line("leave_wait", &written(p.leave_ns));
    }
    match &p.members {
        Members::Alone => {}
        Members::Nodes(nodes) => line("nodes", &joined(nodes)),
        Members::Name {
            host,
            port,
            servers,
        } => {
            line("cluster_name", host);
            line("cluster_port", &port.to_string());
            line("nameservers", &joined(servers));
        }
    }
    for (n, o) in p.origins.iter().enumerate() {
        origin(&mut line, n, o);
    }
    s
}

/// The lines that give origin `n`, `o`.
fn origin(line: &mut dyn FnMut(&str, &str), n: usize, o: &OriginPlan) {
    let mut origin = |what: &str, value: &str| line(&format!("origin.{n}.{what}"), value);
    origin("bucket", &o.bucket);
    origin("host", &o.host);
    origin("region", &o.region);
    origin("tls", &o.tls.to_string());
    origin("path_style", &o.path_style.to_string());
    if let Some(port) = o.port {
        origin("port", &port.to_string());
    }
    if let Some(address) = o.address {
        origin("address", &address.to_string());
    }
}

fn program(data: &[u8]) {
    let lines = data.split(|b| *b == b'\n').count();
    let (p, rest) = match Program::read(data) {
        Ok(read) => read,
        Err(e) => {
            assert!(e.line <= lines, "line {} of {lines}", e.line);
            assert!(!e.what.is_empty());
            assert!(!e.to_string().is_empty());
            return;
        }
    };
    // The settings' lines, where they were; the program's, blank.
    let left: Vec<&[u8]> = rest.split(|b| *b == b'\n').collect();
    assert_eq!(left.len(), lines + 1);
    assert_eq!(left.last(), Some(&&b""[..]));
    for (line, kept) in data.split(|b| *b == b'\n').zip(&left) {
        assert!(kept.is_empty() || *kept == line);
    }
    assert_eq!(p.ports().len(), usize::from(p.cores));
    assert_eq!(p.own(p.cores - 1).port(), p.port + (p.cores - 1));
    assert_eq!(p.sharded(), p.cores > 1 || p.members != Members::Alone);
    for o in &p.origins {
        assert!(o.host_header().ends_with(&o.host));
    }
    let text = describe(&p);
    let again = Program::read(text.as_bytes());
    let (again, _) = again.unwrap_or_else(|e| panic!("{e}, describing as\n{text}"));
    assert_eq!(again, p, "described as\n{text}");
}

/// Base64 without padding.
fn encode(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let mut acc = [0u8; 3];
        acc[..group.len()].copy_from_slice(group);
        let n = u32::from_be_bytes([0, acc[0], acc[1], acc[2]]);
        for k in 0..=group.len() {
            out.push(ALPHABET[(n >> (18 - 6 * k) & 63) as usize]);
        }
    }
    out
}

/// `der` is what `payload`, base64 with its padding gone, says.
fn decodes_to(payload: &[u8], der: &[u8]) {
    let again = encode(der);
    assert_eq!(
        again.len(),
        payload.len(),
        "a block decoded to another length"
    );
    let Some((last, most)) = payload.split_last() else {
        return;
    };
    assert_eq!(&again[..most.len()], most, "a block decoded otherwise");
    let value = |c: u8| ALPHABET.iter().position(|a| *a == c);
    let kept = match payload.len() % 4 {
        2 => 0b11_0000,
        3 => 0b11_1100,
        _ => 0b11_1111,
    };
    let last = value(*last).expect("a last character base64 has");
    assert_eq!(value(again[most.len()]), Some(last & kept));
}

fn pem(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    let Some(blocks) = pem::blocks(&text) else {
        return;
    };
    // Each block's payload, as its lines give it.
    let mut payloads: Vec<String> = Vec::new();
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with("-----BEGIN ") {
            payloads.push(String::new());
            inside = true;
        } else if line.starts_with("-----END ") {
            inside = false;
        } else if inside {
            payloads.last_mut().expect("a block begun").push_str(line);
        }
    }
    assert_eq!(blocks.len(), payloads.len(), "a block begun and not given");
    for (der, payload) in blocks.iter().zip(&payloads) {
        decodes_to(payload.trim_end_matches('=').as_bytes(), der);
    }
}

fuzz_target!(|data: &[u8]| {
    let data = &expand(data)[..];
    program(data);
    pem(data);
    if let Some(ns) = core::str::from_utf8(data).ok().and_then(duration) {
        assert!(ns % MS == 0, "{ns} ns");
    }
});
