// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The keys a DeleteObjects names, forgotten: each `<Key>` of the body
//! sent on to the origin, its XML escapes undone, is forgotten as a
//! write's key is once answered, whatever the origin answered of it.
//! A key that does not decode, or is longer than the store keeps, is
//! one the store holds nothing of.

use crate::cache::Cache;
use crate::store::Path;
use longshore_common::io::Io;

/// What of the store a call sent on whole may change at the origin, and
/// the cache forgets once it is answered, whatever the answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Forgets {
    /// Nothing: a read.
    Nothing,
    /// The object at its key: a write of its tags, its ACL, a version,
    /// a restore, and the like.
    Key,
    /// Every key its body names: a DeleteObjects. While it is at the
    /// origin, every read of its origin is relayed.
    Keys,
}

impl Cache {
    /// Forget every key the body of the call of `i`, a DeleteObjects
    /// still in its chunk, names.
    pub(crate) fn forget_named<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let w = self.conns[i].write;
        let Some(chunk) = w.chunk else {
            return;
        };
        let key_max = self.cfg.store.sizes.key_max as usize;
        let mut at = 0;
        loop {
            let body = &io.buf(chunk.buf())[..w.len as usize];
            let Some((raw, next)) = next_key(body, at) else {
                return;
            };
            at = next;
            let room = &mut self.keys[i * key_max..(i + 1) * key_max];
            let Some(len) = unescape(raw, room) else {
                continue;
            };
            let _: bool = self.landed(i, (w.origin, len as u32));
            let path = Path::new(w.origin, &self.keys[i * key_max..i * key_max + len]);
            let _: bool = self.store.forget(&mut self.x, path);
            self.counts.writes_forgotten += 1;
        }
    }
}

/// The text of the first `<Key>` of `body` at or after `at`, and where
/// its element ends.
fn next_key(body: &[u8], at: usize) -> Option<(&[u8], usize)> {
    const OPEN: &[u8] = b"<Key>";
    const CLOSE: &[u8] = b"</Key>";
    let rest = body.get(at..)?;
    let start = at + rest.windows(OPEN.len()).position(|w| w == OPEN)? + OPEN.len();
    let len = body[start..]
        .windows(CLOSE.len())
        .position(|w| w == CLOSE)?;
    Some((&body[start..start + len], start + len + CLOSE.len()))
}

/// `text`, its XML escapes undone, into `out`: its length, if it fits
/// and every escape is one XML has.
fn unescape(text: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut n = 0;
    let mut at = 0;
    let mut put = |bytes: &[u8], end: &mut usize| -> Option<()> {
        out.get_mut(*end..*end + bytes.len())?
            .copy_from_slice(bytes);
        *end += bytes.len();
        Some(())
    };
    while at < text.len() {
        if text[at] != b'&' {
            put(&text[at..=at], &mut n)?;
            at += 1;
            continue;
        }
        let end = at + text[at..].iter().position(|b| *b == b';')?;
        let name = &text[at + 1..end];
        let mut one = [0u8; 4];
        let bytes: &[u8] = match name {
            b"amp" => b"&",
            b"lt" => b"<",
            b"gt" => b">",
            b"quot" => b"\"",
            b"apos" => b"'",
            [b'#', b'x' | b'X', hex @ ..] => char_of(hex, 16)?.encode_utf8(&mut one).as_bytes(),
            [b'#', digits @ ..] => char_of(digits, 10)?.encode_utf8(&mut one).as_bytes(),
            _ => return None,
        };
        put(bytes, &mut n)?;
        at = end + 1;
    }
    Some(n)
}

/// The character `digits` numbers in `radix`.
fn char_of(digits: &[u8], radix: u32) -> Option<char> {
    let text = core::str::from_utf8(digits).ok()?;
    char::from_u32(u32::from_str_radix(text, radix).ok()?)
}

#[cfg(test)]
#[path = "forget_tests.rs"]
mod tests;
