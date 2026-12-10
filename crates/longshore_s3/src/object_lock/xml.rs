// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Strict, zero-allocation XML 1.0 parsers for S3 Object Lock documents.

use super::{
    DefaultRetention, DefaultRetentionPeriod, LegalHold, ObjectLockConfiguration, ObjectLockError,
    ObjectLockMode, Retention,
};
use crate::multipart::{is_xml_ws, reference, Scan, Tok};
use crate::time::parse_iso8601_utc;

const DEPTH_MAX: usize = 16;
const LEAF_MAX: usize = 64;

/// What a handler makes of an element it is told has opened.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Element {
    /// A value it reads: its text is collected and handed to `on_leaf`.
    Leaf,
    /// A known element that holds only elements: text in it is malformed.
    Container,
    /// An element it does not know, kept for later S3 fields: its contents
    /// are passed over.
    Skip,
}

trait XmlHandler {
    fn on_open(&mut self, path: &[&[u8]]) -> Result<Element, ObjectLockError>;
    fn on_leaf(&mut self, path: &[&[u8]], val: &[u8]) -> Result<(), ObjectLockError>;
}

struct LegalHoldFields(Option<LegalHold>);

impl XmlHandler for LegalHoldFields {
    fn on_open(&mut self, path: &[&[u8]]) -> Result<Element, ObjectLockError> {
        Ok(match path {
            [b"LegalHold", b"Status"] => Element::Leaf,
            _ => Element::Skip,
        })
    }

    fn on_leaf(&mut self, path: &[&[u8]], val: &[u8]) -> Result<(), ObjectLockError> {
        if matches!(path, [b"LegalHold", b"Status"]) {
            if self.0.is_some() {
                return Err(ObjectLockError::Malformed);
            }
            self.0 = Some(LegalHold::parse(val).ok_or(ObjectLockError::Malformed)?);
        }
        Ok(())
    }
}

pub(super) fn parse_legal_hold(xml: &[u8]) -> Result<LegalHold, ObjectLockError> {
    let mut fields = LegalHoldFields(None);
    walk_xml(xml, b"LegalHold", &mut fields)?;
    fields.0.ok_or(ObjectLockError::Malformed)
}

#[derive(Default)]
struct RetentionFields {
    mode: Option<ObjectLockMode>,
    until: Option<u64>,
}

impl XmlHandler for RetentionFields {
    fn on_open(&mut self, path: &[&[u8]]) -> Result<Element, ObjectLockError> {
        Ok(match path {
            [b"Retention", b"Mode" | b"RetainUntilDate"] => Element::Leaf,
            _ => Element::Skip,
        })
    }

    fn on_leaf(&mut self, path: &[&[u8]], val: &[u8]) -> Result<(), ObjectLockError> {
        match path {
            [b"Retention", b"Mode"] => {
                if self.mode.is_some() {
                    return Err(ObjectLockError::Malformed);
                }
                self.mode = Some(ObjectLockMode::parse(val).ok_or(ObjectLockError::Malformed)?);
                Ok(())
            }
            [b"Retention", b"RetainUntilDate"] => {
                if self.until.is_some() {
                    return Err(ObjectLockError::Malformed);
                }
                self.until = Some(parse_iso8601_utc(val).ok_or(ObjectLockError::Malformed)?);
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

pub(super) fn parse_retention(xml: &[u8]) -> Result<Option<Retention>, ObjectLockError> {
    let mut fields = RetentionFields::default();
    walk_xml(xml, b"Retention", &mut fields)?;
    match (fields.mode, fields.until) {
        (None, None) => Ok(None),
        (Some(mode), Some(retain_until_secs)) => Ok(Some(Retention {
            mode,
            retain_until_secs,
        })),
        _ => Err(ObjectLockError::Malformed),
    }
}

#[derive(Default)]
struct CfgFields {
    enabled: bool,
    seen_rule: bool,
    seen_default: bool,
    mode: Option<ObjectLockMode>,
    days: Option<u32>,
    years: Option<u32>,
}

impl XmlHandler for CfgFields {
    fn on_open(&mut self, path: &[&[u8]]) -> Result<Element, ObjectLockError> {
        match path {
            [b"ObjectLockConfiguration", b"ObjectLockEnabled"]
            | [b"ObjectLockConfiguration", b"Rule", b"DefaultRetention", b"Mode" | b"Days" | b"Years"] => {
                Ok(Element::Leaf)
            }
            [b"ObjectLockConfiguration", b"Rule"] => {
                if self.seen_rule {
                    return Err(ObjectLockError::Malformed);
                }
                self.seen_rule = true;
                Ok(Element::Container)
            }
            [b"ObjectLockConfiguration", b"Rule", b"DefaultRetention"] => {
                if self.seen_default {
                    return Err(ObjectLockError::Malformed);
                }
                self.seen_default = true;
                Ok(Element::Container)
            }
            _ => Ok(Element::Skip),
        }
    }

    fn on_leaf(&mut self, path: &[&[u8]], val: &[u8]) -> Result<(), ObjectLockError> {
        match path {
            [b"ObjectLockConfiguration", b"ObjectLockEnabled"] => {
                if self.enabled || val != b"Enabled" {
                    return Err(ObjectLockError::Malformed);
                }
                self.enabled = true;
                Ok(())
            }
            [b"ObjectLockConfiguration", b"Rule", b"DefaultRetention", b"Mode"] => {
                if self.mode.is_some() {
                    return Err(ObjectLockError::Malformed);
                }
                self.mode = Some(ObjectLockMode::parse(val).ok_or(ObjectLockError::Malformed)?);
                Ok(())
            }
            [b"ObjectLockConfiguration", b"Rule", b"DefaultRetention", b"Days"] => {
                if self.days.is_some() {
                    return Err(ObjectLockError::Malformed);
                }
                self.days = Some(parse_pos_u32(val).ok_or(ObjectLockError::Malformed)?);
                Ok(())
            }
            [b"ObjectLockConfiguration", b"Rule", b"DefaultRetention", b"Years"] => {
                if self.years.is_some() {
                    return Err(ObjectLockError::Malformed);
                }
                self.years = Some(parse_pos_u32(val).ok_or(ObjectLockError::Malformed)?);
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

impl CfgFields {
    fn finish(self) -> Result<ObjectLockConfiguration, ObjectLockError> {
        if !self.enabled {
            return Err(ObjectLockError::Malformed);
        }
        let default_retention = if self.seen_rule || self.seen_default {
            let period = match (self.days, self.years) {
                (Some(d), None) => DefaultRetentionPeriod::Days(d),
                (None, Some(y)) => DefaultRetentionPeriod::Years(y),
                _ => return Err(ObjectLockError::Malformed),
            };
            let mode = self.mode.ok_or(ObjectLockError::Malformed)?;
            Some(DefaultRetention::new(mode, period).ok_or(ObjectLockError::Malformed)?)
        } else {
            None
        };
        Ok(ObjectLockConfiguration {
            enabled: self.enabled,
            default_retention,
        })
    }
}

pub(super) fn parse_configuration(xml: &[u8]) -> Result<ObjectLockConfiguration, ObjectLockError> {
    let mut cfg = CfgFields::default();
    walk_xml(xml, b"ObjectLockConfiguration", &mut cfg)?;
    cfg.finish()
}

fn parse_pos_u32(text: &[u8]) -> Option<u32> {
    if text.is_empty() || !text.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let val: u32 = core::str::from_utf8(text).ok()?.parse().ok()?;
    (val > 0).then_some(val)
}

struct Leaf {
    buf: [u8; LEAF_MAX],
    len: usize,
    plain: bool,
}

impl Leaf {
    const fn new() -> Self {
        Leaf {
            buf: [0; LEAF_MAX],
            len: 0,
            plain: true,
        }
    }

    fn push_raw(&mut self, bytes: &[u8]) {
        if let Some(dst) = self
            .len
            .checked_add(bytes.len())
            .and_then(|end| self.buf.get_mut(self.len..end))
        {
            dst.copy_from_slice(bytes);
            self.len += bytes.len();
        } else {
            self.plain = false;
        }
    }

    fn push_text(&mut self, mut text: &[u8]) {
        while self.plain && !text.is_empty() {
            if text[0] == b'&' {
                let Some((ch, used)) = reference(text) else {
                    self.plain = false;
                    return;
                };
                let mut utf8 = [0u8; 4];
                self.push_raw(ch.encode_utf8(&mut utf8).as_bytes());
                text = &text[used..];
            } else {
                let n = text.iter().position(|b| *b == b'&').unwrap_or(text.len());
                self.push_raw(&text[..n]);
                text = &text[n..];
            }
        }
    }
}

struct Walk<'a> {
    open: [&'a [u8]; DEPTH_MAX],
    /// Whether each open element holds only elements (the expected root,
    /// and the containers a handler names), so text in it is malformed.
    container: [bool; DEPTH_MAX],
    depth: usize,
    root_seen: bool,
    wrong_root: bool,
    closed: bool,
    leaf: Option<(usize, Leaf)>,
}

impl<'a> Walk<'a> {
    const fn new() -> Self {
        Walk {
            open: [b""; DEPTH_MAX],
            container: [false; DEPTH_MAX],
            depth: 0,
            root_seen: false,
            wrong_root: false,
            closed: false,
            leaf: None,
        }
    }

    fn on_text(&mut self, text: &[u8], is_cdata: bool) -> Result<(), ObjectLockError> {
        let non_ws = is_cdata || !text.iter().all(|b| is_xml_ws(*b));
        if self.depth == 0 && non_ws {
            return Err(ObjectLockError::Malformed);
        }
        if let Some((ld, ref mut l)) = self.leaf {
            if self.depth == ld {
                if is_cdata {
                    l.push_raw(text);
                } else {
                    l.push_text(text);
                }
            }
        } else if non_ws && self.container[self.depth - 1] {
            return Err(ObjectLockError::Malformed);
        }
        Ok(())
    }

    fn on_open(
        &mut self,
        name: &'a [u8],
        closes: bool,
        expected_root: &[u8],
        handler: &mut impl XmlHandler,
    ) -> Result<(), ObjectLockError> {
        if self.depth == 0 {
            if self.root_seen {
                return Err(ObjectLockError::Malformed);
            }
            self.root_seen = true;
            self.wrong_root = name != expected_root;
        }
        let slot = self
            .open
            .get_mut(self.depth)
            .ok_or(ObjectLockError::Malformed)?;
        *slot = name;
        let mut container = false;
        if let Some((_, ref mut l)) = self.leaf {
            l.plain = false;
        } else if self.wrong_root {
            // Another kind of document: only its form is checked.
        } else if self.depth == 0 {
            container = true;
        } else {
            match handler.on_open(&self.open[..=self.depth])? {
                Element::Leaf if closes => handler.on_leaf(&self.open[..=self.depth], b"")?,
                Element::Leaf => self.leaf = Some((self.depth + 1, Leaf::new())),
                Element::Container => container = true,
                Element::Skip => {}
            }
        }
        self.container[self.depth] = container;
        if !closes {
            self.depth += 1;
        } else if self.depth == 0 {
            self.closed = true;
        }
        Ok(())
    }

    fn on_close(
        &mut self,
        name: &[u8],
        handler: &mut impl XmlHandler,
    ) -> Result<(), ObjectLockError> {
        let up = self
            .depth
            .checked_sub(1)
            .filter(|up| self.open[*up] == name)
            .ok_or(ObjectLockError::Malformed)?;
        if let Some((ld, ref l)) = self.leaf {
            if self.depth == ld {
                if !l.plain {
                    return Err(ObjectLockError::Malformed);
                }
                handler.on_leaf(&self.open[..self.depth], &l.buf[..l.len])?;
                self.leaf = None;
            }
        }
        self.depth = up;
        self.closed |= self.depth == 0;
        Ok(())
    }
}

fn walk_xml(
    xml: &[u8],
    expected_root: &[u8],
    handler: &mut impl XmlHandler,
) -> Result<(), ObjectLockError> {
    let mut scan = Scan::document(xml).ok_or(ObjectLockError::Malformed)?;
    let mut w = Walk::new();
    while let Some(tok) = scan.next() {
        match tok {
            Tok::Bad => return Err(ObjectLockError::Malformed),
            Tok::Other => {}
            Tok::Text(text) => w.on_text(text, false)?,
            Tok::Cdata(text) => w.on_text(text, true)?,
            Tok::Open(name, closes) => {
                w.on_open(name, closes, expected_root, handler)?;
            }
            Tok::Close(name) => w.on_close(name, handler)?,
        }
    }
    if !w.root_seen || !w.closed || w.depth != 0 {
        return Err(ObjectLockError::Malformed);
    }
    if w.wrong_root {
        return Err(ObjectLockError::NotAnObjectLockDocument);
    }
    Ok(())
}
