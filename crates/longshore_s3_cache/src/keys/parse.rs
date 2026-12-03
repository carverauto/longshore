// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Reading a key file into a table. The format is in [`crate::keys`].

use super::table::{Full, Grant, Table};
use super::{KeyFault, KeyFileError};

/// Read `text` into `table`, which is emptied first. On an error the table
/// holds part of the file, and the caller does not use it.
pub(super) fn parse(text: &[u8], table: &mut Table) -> Result<(), KeyFileError> {
    table.clear();
    for (n, raw) in text.split(|b| *b == b'\n').enumerate() {
        let line = u32::try_from(n + 1).unwrap_or(u32::MAX);
        let fail = |fault| KeyFileError::new(line, fault);
        let content = raw.strip_suffix(b"\r").unwrap_or(raw);
        let mut words = content
            .split(|b| *b == b' ' || *b == b'\t')
            .filter(|w| !w.is_empty());
        let Some(id) = words.next() else {
            continue;
        };
        if id.starts_with(b"#") {
            continue;
        }
        let secret = words.next().ok_or(fail(KeyFault::Line))?;
        let (id_max, secret_max) = table.id_secret_max();
        if id.len() > id_max || !id.iter().all(|b| id_byte(*b)) {
            return Err(fail(KeyFault::Id));
        }
        if secret.len() > secret_max || !secret.iter().all(u8::is_ascii_graphic) {
            return Err(fail(KeyFault::Secret));
        }
        if table.find(id).is_some() {
            return Err(fail(KeyFault::Twice));
        }
        let k = table
            .push_key(id, secret)
            .map_err(|full| fail(full.into()))?;
        for word in words {
            grant(table, k, word).map_err(fail)?;
        }
    }
    Ok(())
}

/// A byte an access key id may have: what fits in a `Credential=` value.
fn id_byte(b: u8) -> bool {
    b.is_ascii_graphic() && !matches!(b, b'/' | b',' | b'=' | b'#')
}

impl From<Full> for KeyFault {
    fn from(full: Full) -> KeyFault {
        match full {
            Full::Keys => KeyFault::Keys,
            Full::Grants => KeyFault::Grants,
        }
    }
}

/// One grant, `ORIGIN:RIGHTS:PREFIX`, added to key `k`.
fn grant(table: &mut Table, k: usize, word: &[u8]) -> Result<(), KeyFault> {
    let mut parts = word.splitn(3, |b| *b == b':');
    let (Some(origin), Some(rights), Some(prefix)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(KeyFault::Grant);
    };
    let origin = number(origin).ok_or(KeyFault::Grant)?;
    let (read, write) = match rights {
        b"r" => (true, false),
        b"w" => (false, true),
        b"rw" => (true, true),
        b"-" => (false, false),
        _ => return Err(KeyFault::Grant),
    };
    let (g, slot) = table.grant_slot(k)?;
    let len = decode(prefix, slot)?;
    let twice = table.grants(k).iter().enumerate().any(|(h, other)| {
        other.origin == origin && table.prefix(k, h) == table.prefix_slot(k, g, len)
    });
    if twice {
        return Err(KeyFault::Twice);
    }
    table.push_grant(
        k,
        Grant {
            origin,
            prefix_len: len as u16,
            read,
            write,
        },
    );
    Ok(())
}

/// A decimal origin number of at most five digits that fits a `u16`.
fn number(digits: &[u8]) -> Option<u16> {
    if digits.is_empty() || digits.len() > 5 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let n = digits
        .iter()
        .fold(0u32, |n, d| n * 10 + u32::from(d - b'0'));
    u16::try_from(n).ok()
}

/// `prefix` with each `%XX` read as the byte it names, into `out`.
/// Returns the length.
fn decode(prefix: &[u8], out: &mut [u8]) -> Result<usize, KeyFault> {
    let hex = |b: u8| char::from(b).to_digit(16).map(|d| d as u8);
    let (mut n, mut at) = (0, 0);
    while let Some(&b) = prefix.get(at) {
        let byte = if b == b'%' {
            let pair = prefix.get(at + 1..at + 3).ok_or(KeyFault::Grant)?;
            at += 3;
            hex(pair[0])
                .zip(hex(pair[1]))
                .map(|(h, l)| h << 4 | l)
                .ok_or(KeyFault::Grant)?
        } else {
            at += 1;
            b
        };
        *out.get_mut(n).ok_or(KeyFault::Prefix)? = byte;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;
