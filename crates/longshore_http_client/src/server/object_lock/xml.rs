// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Strict, zero-allocation XML parsing and formatting for Object Lock
//! configuration, object retention, and legal hold documents.

use super::{HoldStatus, LockMode, LockPeriod};
use crate::server::dates::{iso8601_utc, parse_iso8601_utc};

/// Strip optional `prefix:` namespace qualifier from an XML element name.
fn local_name(name: &[u8]) -> &[u8] {
    match name.iter().position(|b| *b == b':') {
        Some(at) => &name[at + 1..],
        None => name,
    }
}

const fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

struct XmlReader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> XmlReader<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn rest(&self) -> &'a [u8] {
        &self.bytes[self.pos..]
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && is_ws(self.bytes[self.pos]) {
            self.pos += 1;
        }
    }

    fn skip_misc(&mut self) -> Result<(), ()> {
        loop {
            self.skip_ws();
            if self.rest().starts_with(b"<!--") {
                let after = &self.rest()[4..];
                let end = after.windows(3).position(|w| w == b"-->").ok_or(())?;
                self.pos += 4 + end + 3;
            } else if self.rest().starts_with(b"<?") {
                let after = &self.rest()[2..];
                let end = after.windows(2).position(|w| w == b"?>").ok_or(())?;
                self.pos += 2 + end + 2;
            } else {
                return Ok(());
            }
        }
    }

    /// Read the next start tag (`Ok(Some((local_name, self_closing)))`), or
    /// `Ok(None)` if at EOF or `</`.
    fn next_open(&mut self) -> Result<Option<(&'a [u8], bool)>, ()> {
        self.skip_misc()?;
        if self.pos == self.bytes.len() || self.rest().starts_with(b"</") {
            return Ok(None);
        }
        if !self.rest().starts_with(b"<") || self.rest().starts_with(b"<!") {
            return Err(());
        }
        self.pos += 1;
        let start = self.pos;
        while self.pos < self.bytes.len()
            && !is_ws(self.bytes[self.pos])
            && !matches!(self.bytes[self.pos], b'>' | b'/' | b'<')
        {
            self.pos += 1;
        }
        let raw_name = &self.bytes[start..self.pos];
        if raw_name.is_empty() || self.bytes.get(self.pos) == Some(&b'<') {
            return Err(());
        }
        let self_closing = self.skip_attrs()?;
        Ok(Some((local_name(raw_name), self_closing)))
    }

    fn skip_attrs(&mut self) -> Result<bool, ()> {
        let mut quote: Option<u8> = None;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                } else if b == b'<' {
                    return Err(());
                }
                continue;
            }
            match b {
                b'"' | b'\'' => quote = Some(b),
                b'<' => return Err(()),
                b'>' => return Ok(false),
                b'/' if self.bytes.get(self.pos) == Some(&b'>') => {
                    self.pos += 1;
                    return Ok(true);
                }
                _ => {}
            }
        }
        Err(())
    }

    fn read_end(&mut self, expected: &[u8]) -> Result<(), ()> {
        self.skip_misc()?;
        if !self.rest().starts_with(b"</") {
            return Err(());
        }
        self.pos += 2;
        let start = self.pos;
        while self.pos < self.bytes.len()
            && !is_ws(self.bytes[self.pos])
            && !matches!(self.bytes[self.pos], b'>' | b'<' | b'/')
        {
            self.pos += 1;
        }
        if local_name(&self.bytes[start..self.pos]) != expected {
            return Err(());
        }
        self.skip_ws();
        if self.bytes.get(self.pos) != Some(&b'>') {
            return Err(());
        }
        self.pos += 1;
        Ok(())
    }

    fn read_leaf(&mut self, name: &[u8], self_closing: bool, out: &mut [u8]) -> Result<usize, ()> {
        if self_closing {
            return Ok(0);
        }
        let mut n = 0usize;
        loop {
            let start = self.pos;
            while self.pos < self.bytes.len() && self.bytes[self.pos] != b'<' {
                self.pos += 1;
            }
            if self.pos == self.bytes.len() {
                return Err(());
            }
            if self.pos > start {
                let chunk = &self.bytes[start..self.pos];
                n += crate::server::xml::unescape(chunk, &mut out[n..]).ok_or(())?;
            }
            if self.rest().starts_with(b"</") {
                break;
            } else if self.rest().starts_with(b"<!--") {
                let end = self.rest()[4..]
                    .windows(3)
                    .position(|w| w == b"-->")
                    .ok_or(())?;
                self.pos += 4 + end + 3;
            } else if self.rest().starts_with(b"<?") {
                let end = self.rest()[2..]
                    .windows(2)
                    .position(|w| w == b"?>")
                    .ok_or(())?;
                self.pos += 2 + end + 2;
            } else if self.rest().starts_with(b"<![CDATA[") {
                let after = &self.rest()[9..];
                let end = after.windows(3).position(|w| w == b"]]>").ok_or(())?;
                let dst = out.get_mut(n..n + end).ok_or(())?;
                dst.copy_from_slice(&after[..end]);
                n += end;
                self.pos += 9 + end + 3;
            } else {
                return Err(());
            }
        }
        self.read_end(name)?;
        Ok(n)
    }

    fn finish(&mut self) -> Result<(), ()> {
        self.skip_misc()?;
        if self.pos == self.bytes.len() {
            Ok(())
        } else {
            Err(())
        }
    }
}

fn parse_pos_u32(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() {
        return None;
    }
    let n: u32 = core::str::from_utf8(bytes).ok()?.parse().ok()?;
    (n > 0).then_some(n)
}

fn parse_default_retention(r: &mut XmlReader<'_>) -> Result<(LockMode, LockPeriod), ()> {
    let mut mode: Option<LockMode> = None;
    let mut period: Option<LockPeriod> = None;
    let mut text = [0u8; 64];
    while let Some((tag, sc)) = r.next_open()? {
        let n = r.read_leaf(tag, sc, &mut text)?;
        let val = &text[..n];
        match tag {
            b"Mode" if mode.is_none() => mode = Some(LockMode::parse(val).ok_or(())?),
            b"Days" if period.is_none() => {
                period = Some(LockPeriod::Days(parse_pos_u32(val).ok_or(())?))
            }
            b"Years" if period.is_none() => {
                period = Some(LockPeriod::Years(parse_pos_u32(val).ok_or(())?))
            }
            _ => return Err(()),
        }
    }
    r.read_end(b"DefaultRetention")?;
    Ok((mode.ok_or(())?, period.ok_or(())?))
}

fn parse_rule(r: &mut XmlReader<'_>) -> Result<(LockMode, LockPeriod), ()> {
    let mut default_ret: Option<(LockMode, LockPeriod)> = None;
    while let Some((tag, sc)) = r.next_open()? {
        if tag != b"DefaultRetention" || sc || default_ret.is_some() {
            return Err(());
        }
        default_ret = Some(parse_default_retention(r)?);
    }
    r.read_end(b"Rule")?;
    default_ret.ok_or(())
}

/// Parse an `<ObjectLockConfiguration>` XML document.
pub(super) fn parse_object_lock_configuration(
    body: &[u8],
) -> Result<Option<(LockMode, LockPeriod)>, ()> {
    let mut r = XmlReader::new(body);
    let Some((b"ObjectLockConfiguration", sc)) = r.next_open()? else {
        return Err(());
    };
    if sc {
        return Err(());
    }
    let mut enabled = false;
    let mut rule: Option<(LockMode, LockPeriod)> = None;
    let mut text = [0u8; 64];
    while let Some((tag, child_sc)) = r.next_open()? {
        match tag {
            b"ObjectLockEnabled" if !enabled => {
                let n = r.read_leaf(tag, child_sc, &mut text)?;
                if &text[..n] != b"Enabled" {
                    return Err(());
                }
                enabled = true;
            }
            b"Rule" if !child_sc && rule.is_none() => rule = Some(parse_rule(&mut r)?),
            _ => return Err(()),
        }
    }
    r.read_end(b"ObjectLockConfiguration")?;
    r.finish()?;
    if !enabled {
        return Err(());
    }
    Ok(rule)
}

/// Parse a `<Retention>` XML document (`Ok(None)` for `<Retention/>` or `<Retention></Retention>`).
pub(super) fn parse_retention(body: &[u8]) -> Result<Option<(LockMode, u64)>, ()> {
    let mut r = XmlReader::new(body);
    let Some((b"Retention", sc)) = r.next_open()? else {
        return Err(());
    };
    if sc {
        r.finish()?;
        return Ok(None);
    }
    let mut mode: Option<LockMode> = None;
    let mut until: Option<u64> = None;
    let mut text = [0u8; 64];
    while let Some((tag, child_sc)) = r.next_open()? {
        let n = r.read_leaf(tag, child_sc, &mut text)?;
        let val = &text[..n];
        match tag {
            b"Mode" if mode.is_none() => mode = Some(LockMode::parse(val).ok_or(())?),
            b"RetainUntilDate" if until.is_none() => {
                until = Some(parse_iso8601_utc(val).ok_or(())?);
            }
            _ => return Err(()),
        }
    }
    r.read_end(b"Retention")?;
    r.finish()?;
    match (mode, until) {
        (None, None) => Ok(None),
        (Some(m), Some(u)) => Ok(Some((m, u))),
        _ => Err(()),
    }
}

/// Parse a `<LegalHold>` XML document.
pub(super) fn parse_legal_hold(body: &[u8]) -> Result<HoldStatus, ()> {
    let mut r = XmlReader::new(body);
    let Some((b"LegalHold", sc)) = r.next_open()? else {
        return Err(());
    };
    if sc {
        return Err(());
    }
    let mut status: Option<HoldStatus> = None;
    let mut text = [0u8; 64];
    while let Some((tag, child_sc)) = r.next_open()? {
        if tag != b"Status" || status.is_some() {
            return Err(());
        }
        let n = r.read_leaf(tag, child_sc, &mut text)?;
        status = Some(HoldStatus::parse(&text[..n]).ok_or(())?);
    }
    r.read_end(b"LegalHold")?;
    r.finish()?;
    status.ok_or(())
}

struct XmlWriter<'a> {
    out: &'a mut [u8],
    n: usize,
}

impl<'a> XmlWriter<'a> {
    fn new(out: &'a mut [u8]) -> Self {
        Self { out, n: 0 }
    }

    fn put(&mut self, bytes: &[u8]) -> Option<()> {
        let dst = self.out.get_mut(self.n..self.n + bytes.len())?;
        dst.copy_from_slice(bytes);
        self.n += bytes.len();
        Some(())
    }

    fn put_u32(&mut self, v: u32) -> Option<()> {
        let mut digits = [0u8; 10];
        let n = crate::server::identity::put_decimal(&mut digits, v);
        self.put(&digits[..n])
    }
}

/// Format an `<ObjectLockConfiguration>` XML response into `out`.
pub(super) fn write_object_lock_configuration(
    out: &mut [u8],
    default_retention: Option<(LockMode, LockPeriod)>,
) -> Option<usize> {
    let mut w = XmlWriter::new(out);
    w.put(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
          <ObjectLockConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
          <ObjectLockEnabled>Enabled</ObjectLockEnabled>",
    )?;
    if let Some((mode, period)) = default_retention {
        w.put(b"<Rule><DefaultRetention><Mode>")?;
        w.put(mode.as_bytes())?;
        w.put(b"</Mode>")?;
        match period {
            LockPeriod::Days(d) => {
                w.put(b"<Days>")?;
                w.put_u32(d)?;
                w.put(b"</Days>")?;
            }
            LockPeriod::Years(y) => {
                w.put(b"<Years>")?;
                w.put_u32(y)?;
                w.put(b"</Years>")?;
            }
        }
        w.put(b"</DefaultRetention></Rule>")?;
    }
    w.put(b"</ObjectLockConfiguration>")?;
    Some(w.n)
}

/// Format a `<Retention>` XML response into `out`.
pub(super) fn write_retention(out: &mut [u8], mode: LockMode, retain_until: u64) -> Option<usize> {
    let mut w = XmlWriter::new(out);
    let ts = iso8601_utc(retain_until);
    w.put(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
          <Retention xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Mode>",
    )?;
    w.put(mode.as_bytes())?;
    w.put(b"</Mode><RetainUntilDate>")?;
    w.put(&ts)?;
    w.put(b"</RetainUntilDate></Retention>")?;
    Some(w.n)
}

/// Format a `<LegalHold>` XML response into `out`.
pub(super) fn write_legal_hold(out: &mut [u8], status: HoldStatus) -> Option<usize> {
    let mut w = XmlWriter::new(out);
    w.put(
        b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
          <LegalHold xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Status>",
    )?;
    w.put(status.as_bytes())?;
    w.put(b"</Status></LegalHold>")?;
    Some(w.n)
}
