// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! The chunked body decoder faces whatever a server sends. It must never
//! panic, keep the promises `feed` makes on every call, give the same
//! verdict however the bytes are split, and agree with a plain reading of
//! RFC 9112 section 7.1: a body it decodes whole is the body that reading
//! gives, and a body that reading gives, the decoder decodes. A body it
//! decodes, written again as chunks, decodes to itself.
//!
//! The first byte sets the size of the pieces the bytes arrive in; the
//! rest is the body as it came.

use libfuzzer_sys::fuzz_target;
use longshore_http_client::chunked::Chunked;

/// What a decoder made of some bytes: the body decoded, whether the body
/// ended, and the bytes it took; or that it refused them.
type Verdict = Option<(Vec<u8>, bool, usize)>;

/// Feed `raw` in pieces of `step` bytes, each placed right after the body
/// decoded so far, as the client places them.
fn decode(raw: &[u8], step: usize) -> Verdict {
    let mut buf = vec![0u8; raw.len()];
    let (mut d, mut decoded, mut fed) = (Chunked::new(), 0usize, 0usize);
    while fed < raw.len() && !d.is_done() {
        let n = step.clamp(1, raw.len() - fed);
        let start = decoded;
        buf[start..start + n].copy_from_slice(&raw[fed..fed + n]);
        let used = d.feed(&mut buf, &mut decoded, start, start + n).ok()?;
        assert!(used <= n, "consumed more than it was given");
        assert!(used == n || d.is_done(), "stopped short without being done");
        assert!(decoded <= start + used, "decoded past the bytes it read");
        fed += used;
    }
    buf.truncate(decoded);
    Some((buf, d.is_done(), fed))
}

/// The hexadecimal size at the start of `raw` and the bytes after it.
fn size(raw: &[u8]) -> Option<(u64, &[u8])> {
    let digits = raw.iter().take_while(|b| b.is_ascii_hexdigit()).count();
    if digits == 0 || digits > 16 {
        return None;
    }
    let text = core::str::from_utf8(&raw[..digits]).ok()?;
    Some((u64::from_str_radix(text, 16).ok()?, &raw[digits..]))
}

/// `raw` up to and past the next CRLF, if the line holds no other CR or LF.
fn line(raw: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = raw.windows(2).position(|w| w == b"\r\n")?;
    let (text, rest) = (&raw[..end], &raw[end + 2..]);
    (!text.iter().any(|b| matches!(b, b'\r' | b'\n'))).then_some((text, rest))
}

/// A whole chunked body read plainly: sizes with optional blanks and an
/// extension after them, data, trailer lines, a blank line. The body and
/// the bytes it took, or `None` if `raw` holds no whole body that way.
fn plainly(mut raw: &[u8]) -> Option<(Vec<u8>, usize)> {
    let whole = raw.len();
    let mut body = Vec::new();
    loop {
        let (n, rest) = size(raw)?;
        let (tail, rest) = line(rest)?;
        let after = tail.trim_ascii_start();
        let blanks = tail.len() - after.len();
        if !(after.is_empty() || after.starts_with(b";")) {
            return None;
        }
        if tail[..blanks].iter().any(|b| !matches!(b, b' ' | b'\t')) {
            return None;
        }
        if n == 0 {
            raw = rest;
            break;
        }
        let n = usize::try_from(n).ok()?;
        let data = rest.get(..n)?;
        body.extend_from_slice(data);
        raw = rest[n..].strip_prefix(b"\r\n")?;
    }
    loop {
        let (text, rest) = line(raw)?;
        raw = rest;
        if text.is_empty() {
            return Some((body, whole - raw.len()));
        }
    }
}

/// `body` as chunks of `piece` bytes each, a last chunk and no trailer.
fn chunks(body: &[u8], piece: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for c in body.chunks(piece.max(1)) {
        out.extend_from_slice(format!("{:x}\r\n", c.len()).as_bytes());
        out.extend_from_slice(c);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"0\r\n\r\n");
    out
}

fuzz_target!(|data: &[u8]| {
    let Some((&step, raw)) = data.split_first() else {
        return;
    };
    let whole = decode(raw, raw.len());
    assert_eq!(
        decode(raw, usize::from(step)),
        whole,
        "the split changed the verdict"
    );
    assert_eq!(
        decode(raw, 1),
        whole,
        "a byte at a time changed the verdict"
    );
    match (&whole, plainly(raw)) {
        (Some((body, true, used)), Some((plain, took))) => {
            assert_eq!((body, *used), (&plain, took));
        }
        (Some((_, true, _)), None) => panic!("decoded a body a plain reading refuses"),
        (_, Some(_)) => panic!("refused or did not finish a body a plain reading takes"),
        (_, None) => {}
    }
    if let Some((body, true, _)) = whole {
        let again = chunks(&body, usize::from(step));
        assert_eq!(decode(&again, again.len()), Some((body, true, again.len())));
    }
});
