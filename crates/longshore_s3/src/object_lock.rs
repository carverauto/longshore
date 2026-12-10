// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! S3 Object Lock types, strict XML parsers, and zero-allocation writers.

use crate::time::iso8601_utc;

mod xml;

/// S3 Object Lock namespace emitted on all outgoing Object Lock XML documents.
const S3_XMLNS: &[u8] = b"http://s3.amazonaws.com/doc/2006-03-01/";

/// Retention mode for an S3 Object Lock object version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjectLockMode {
    /// Protected against deletion and shortening unless governance bypass is permitted.
    Governance,
    /// Strictly immutable until `retain_until_secs` for all callers including root.
    Compliance,
}

impl ObjectLockMode {
    /// Wire header and XML representation (`"GOVERNANCE"` or `"COMPLIANCE"`).
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            ObjectLockMode::Governance => "GOVERNANCE",
            ObjectLockMode::Compliance => "COMPLIANCE",
        }
    }

    /// Parse `"GOVERNANCE"` or `"COMPLIANCE"`.
    #[inline]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        match bytes {
            b"GOVERNANCE" => Some(ObjectLockMode::Governance),
            b"COMPLIANCE" => Some(ObjectLockMode::Compliance),
            _ => None,
        }
    }
}

/// Legal hold status for an S3 Object Lock object version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LegalHold {
    /// Legal hold is active (`"ON"`): prevents deletion regardless of retention.
    On,
    /// Legal hold is inactive (`"OFF"`).
    Off,
}

impl LegalHold {
    /// Wire header and XML representation (`"ON"` or `"OFF"`).
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            LegalHold::On => "ON",
            LegalHold::Off => "OFF",
        }
    }

    /// Parse `"ON"` or `"OFF"`.
    #[inline]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        match bytes {
            b"ON" => Some(LegalHold::On),
            b"OFF" => Some(LegalHold::Off),
            _ => None,
        }
    }

    /// Parse a `<LegalHold><Status>ON|OFF</Status></LegalHold>` XML document.
    pub fn parse_xml(xml: &[u8]) -> Result<LegalHold, ObjectLockError> {
        xml::parse_legal_hold(xml)
    }
}

/// Retention period for an object: mode and UTC retain-until Unix seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Retention {
    mode: ObjectLockMode,
    retain_until_secs: u64,
}

impl Retention {
    /// Create a retention period from a lock mode and UTC retain-until Unix
    /// seconds. Returns `None` past `9999-12-31T23:59:59Z`
    /// ([`ISO8601_MAX_SECS`](crate::time::ISO8601_MAX_SECS)), the latest
    /// instant S3's date format can say, so the date sent is always the one
    /// asked for.
    #[inline]
    pub const fn new(mode: ObjectLockMode, retain_until_secs: u64) -> Option<Self> {
        if retain_until_secs > crate::time::ISO8601_MAX_SECS {
            return None;
        }
        Some(Retention {
            mode,
            retain_until_secs,
        })
    }

    /// The retention lock mode.
    #[inline]
    pub const fn mode(self) -> ObjectLockMode {
        self.mode
    }

    /// The retain-until instant in Unix seconds UTC.
    #[inline]
    pub const fn retain_until_secs(self) -> u64 {
        self.retain_until_secs
    }

    /// Parse a `<Retention>` XML document. Returns `Ok(None)` for `<Retention/>` or
    /// `<Retention></Retention>`, `Ok(Some(Retention))` when both `<Mode>` and
    /// `<RetainUntilDate>` are present and valid, or an [`ObjectLockError`].
    pub fn parse(xml: &[u8]) -> Result<Option<Retention>, ObjectLockError> {
        xml::parse_retention(xml)
    }
}

/// Object Lock headers for `PutObject`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ObjectLock {
    retention: Option<Retention>,
    legal_hold: Option<LegalHold>,
}

impl ObjectLock {
    /// An empty `ObjectLock` with no retention or legal hold headers.
    #[inline]
    pub const fn new() -> Self {
        ObjectLock {
            retention: None,
            legal_hold: None,
        }
    }

    /// This value with `retention` set.
    #[inline]
    pub const fn with_retention(mut self, retention: Option<Retention>) -> Self {
        self.retention = retention;
        self
    }

    /// This value with `legal_hold` set.
    #[inline]
    pub const fn with_legal_hold(mut self, legal_hold: Option<LegalHold>) -> Self {
        self.legal_hold = legal_hold;
        self
    }

    /// Retention settings to send on `PutObject`, if any.
    #[inline]
    pub const fn retention(self) -> Option<Retention> {
        self.retention
    }

    /// Legal hold status to send on `PutObject`, if any.
    #[inline]
    pub const fn legal_hold(self) -> Option<LegalHold> {
        self.legal_hold
    }
}

/// Bucket default retention duration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DefaultRetentionPeriod {
    /// Positive number of days.
    Days(u32),
    /// Positive number of years.
    Years(u32),
}

/// Default retention rule on a bucket Object Lock configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DefaultRetention {
    mode: ObjectLockMode,
    period: DefaultRetentionPeriod,
}

impl DefaultRetention {
    /// Create a default retention rule. Returns `None` if `Days(0)` or `Years(0)`.
    #[inline]
    pub const fn new(mode: ObjectLockMode, period: DefaultRetentionPeriod) -> Option<Self> {
        let zero = match period {
            DefaultRetentionPeriod::Days(d) => d == 0,
            DefaultRetentionPeriod::Years(y) => y == 0,
        };
        if zero {
            return None;
        }
        Some(DefaultRetention { mode, period })
    }

    /// The default retention mode.
    #[inline]
    pub const fn mode(self) -> ObjectLockMode {
        self.mode
    }

    /// The default retention period.
    #[inline]
    pub const fn period(self) -> DefaultRetentionPeriod {
        self.period
    }
}

/// Bucket Object Lock configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ObjectLockConfiguration {
    enabled: bool,
    default_retention: Option<DefaultRetention>,
}

impl ObjectLockConfiguration {
    /// An enabled bucket Object Lock configuration with optional default retention.
    #[inline]
    pub const fn enabled(default_retention: Option<DefaultRetention>) -> Self {
        ObjectLockConfiguration {
            enabled: true,
            default_retention,
        }
    }

    /// Whether Object Lock is enabled (`<ObjectLockEnabled>Enabled</ObjectLockEnabled>`).
    #[inline]
    pub const fn is_enabled(self) -> bool {
        self.enabled
    }

    /// The bucket's default retention rule, if configured.
    #[inline]
    pub const fn default_retention(self) -> Option<DefaultRetention> {
        self.default_retention
    }

    /// Parse an `<ObjectLockConfiguration>` XML document.
    pub fn parse(xml: &[u8]) -> Result<Self, ObjectLockError> {
        xml::parse_configuration(xml)
    }
}

/// Errors returned when parsing an Object Lock XML document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjectLockError {
    /// Well-formed XML whose root element is not the expected Object Lock element.
    NotAnObjectLockDocument,
    /// Not well-formed XML, or missing/duplicate/invalid Object Lock fields.
    Malformed,
}

/// Write an `<ObjectLockConfiguration>` document into `out`. Returns `None` if `out` is too small
/// or `cfg` is not enabled.
pub fn write_object_lock_configuration(
    out: &mut [u8],
    cfg: &ObjectLockConfiguration,
) -> Option<usize> {
    if !cfg.enabled {
        return None;
    }
    let mut w = Writer { out, pos: 0 };
    w.put(b"<ObjectLockConfiguration xmlns=\"")?;
    w.put(S3_XMLNS)?;
    w.put(b"\"><ObjectLockEnabled>Enabled</ObjectLockEnabled>")?;
    if let Some(rule) = cfg.default_retention {
        w.put(b"<Rule><DefaultRetention><Mode>")?;
        w.put(rule.mode.as_str().as_bytes())?;
        w.put(b"</Mode>")?;
        match rule.period {
            DefaultRetentionPeriod::Days(d) => {
                w.put(b"<Days>")?;
                w.put_u32(d)?;
                w.put(b"</Days>")?;
            }
            DefaultRetentionPeriod::Years(y) => {
                w.put(b"<Years>")?;
                w.put_u32(y)?;
                w.put(b"</Years>")?;
            }
        }
        w.put(b"</DefaultRetention></Rule>")?;
    }
    w.put(b"</ObjectLockConfiguration>")?;
    Some(w.pos)
}

/// Write a `<Retention>` document into `out` (self-closing `<Retention .../>` when `None`).
/// Returns `None` if `out` is too small.
pub fn write_retention(out: &mut [u8], retention: Option<&Retention>) -> Option<usize> {
    let mut w = Writer { out, pos: 0 };
    match retention {
        None => {
            w.put(b"<Retention xmlns=\"")?;
            w.put(S3_XMLNS)?;
            w.put(b"\"/>")?;
        }
        Some(r) => {
            w.put(b"<Retention xmlns=\"")?;
            w.put(S3_XMLNS)?;
            w.put(b"\"><Mode>")?;
            w.put(r.mode.as_str().as_bytes())?;
            w.put(b"</Mode><RetainUntilDate>")?;
            w.put(&iso8601_utc(r.retain_until_secs))?;
            w.put(b"</RetainUntilDate></Retention>")?;
        }
    }
    Some(w.pos)
}

/// Write a `<LegalHold>` document into `out`. Returns `None` if `out` is too small.
pub fn write_legal_hold(out: &mut [u8], hold: LegalHold) -> Option<usize> {
    let mut w = Writer { out, pos: 0 };
    w.put(b"<LegalHold xmlns=\"")?;
    w.put(S3_XMLNS)?;
    w.put(b"\"><Status>")?;
    w.put(hold.as_str().as_bytes())?;
    w.put(b"</Status></LegalHold>")?;
    Some(w.pos)
}

struct Writer<'a> {
    out: &'a mut [u8],
    pos: usize,
}

impl Writer<'_> {
    fn put(&mut self, bytes: &[u8]) -> Option<()> {
        let end = self.pos.checked_add(bytes.len())?;
        self.out.get_mut(self.pos..end)?.copy_from_slice(bytes);
        self.pos = end;
        Some(())
    }

    fn put_u32(&mut self, mut n: u32) -> Option<()> {
        let mut buf = [0u8; 10];
        let mut i = buf.len();
        loop {
            i -= 1;
            buf[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        self.put(&buf[i..])
    }
}

#[cfg(test)]
mod tests;
