// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! S3 Object Lock state, configuration, header parsing, and enforcement.

use super::dates::{add_utc_years, iso8601_utc, parse_iso8601_utc};
use super::errors::{invalid_argument, invalid_request, S3Error, ACCESS_DENIED};
use super::{Conn, Server};
use crate::head::HeadWriter;

mod ops;
mod xml;

/// Object Lock retention mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LockMode {
    /// Governance mode: protected, but bypassable with `x-amz-bypass-governance-retention: true`.
    Governance,
    /// Compliance mode: strictly immutable until `RetainUntilDate` expires.
    Compliance,
}

impl LockMode {
    /// Wire header / XML representation.
    pub(super) const fn as_bytes(self) -> &'static [u8] {
        match self {
            LockMode::Governance => b"GOVERNANCE",
            LockMode::Compliance => b"COMPLIANCE",
        }
    }

    pub(super) fn parse(bytes: &[u8]) -> Option<Self> {
        match bytes {
            b"GOVERNANCE" => Some(LockMode::Governance),
            b"COMPLIANCE" => Some(LockMode::Compliance),
            _ => None,
        }
    }
}

/// Bucket default Object Lock retention duration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LockPeriod {
    /// Retention duration in days (`now + days * 86_400`).
    Days(u32),
    /// Retention duration in calendar UTC years (clamping Feb 29 to Feb 28).
    Years(u32),
}

/// Object Lock legal hold status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HoldStatus {
    /// Legal hold is active (`ON`).
    On,
    /// Legal hold is inactive (`OFF`).
    Off,
}

impl HoldStatus {
    /// Wire header / XML representation.
    pub(super) const fn as_bytes(self) -> &'static [u8] {
        match self {
            HoldStatus::On => b"ON",
            HoldStatus::Off => b"OFF",
        }
    }

    pub(super) fn parse(bytes: &[u8]) -> Option<Self> {
        match bytes {
            b"ON" => Some(HoldStatus::On),
            b"OFF" => Some(HoldStatus::Off),
            _ => None,
        }
    }
}

/// Bucket-level Object Lock configuration kept by [`Server`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ObjectLockConfig {
    pub(super) default_retention: Option<(LockMode, LockPeriod)>,
}

/// Per-object-version Object Lock state.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub(super) struct ObjectLockState {
    pub(super) mode: Option<LockMode>,
    pub(super) retain_until: Option<u64>,
    pub(super) legal_hold: Option<HoldStatus>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum HeaderVal<T> {
    Absent,
    Valid(T),
    Invalid,
}

/// Parsed `x-amz-object-lock-*` request headers on [`Conn`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct LockHeaders {
    pub(super) mode: HeaderVal<LockMode>,
    pub(super) retain_until: HeaderVal<u64>,
    pub(super) legal_hold: HeaderVal<HoldStatus>,
}

impl LockHeaders {
    pub(super) const NONE: LockHeaders = LockHeaders {
        mode: HeaderVal::Absent,
        retain_until: HeaderVal::Absent,
        legal_hold: HeaderVal::Absent,
    };

    pub(super) fn read<'a>(header: impl Fn(&str) -> Option<&'a [u8]>) -> LockHeaders {
        let mode = match header("x-amz-object-lock-mode") {
            None => HeaderVal::Absent,
            Some(v) => LockMode::parse(v).map_or(HeaderVal::Invalid, HeaderVal::Valid),
        };
        let retain_until = match header("x-amz-object-lock-retain-until-date") {
            None => HeaderVal::Absent,
            Some(v) => parse_iso8601_utc(v).map_or(HeaderVal::Invalid, HeaderVal::Valid),
        };
        let legal_hold = match header("x-amz-object-lock-legal-hold") {
            None => HeaderVal::Absent,
            Some(v) => HoldStatus::parse(v).map_or(HeaderVal::Invalid, HeaderVal::Valid),
        };
        LockHeaders {
            mode,
            retain_until,
            legal_hold,
        }
    }

    pub(super) const fn any_sent(&self) -> bool {
        !matches!(self.mode, HeaderVal::Absent)
            || !matches!(self.retain_until, HeaderVal::Absent)
            || !matches!(self.legal_hold, HeaderVal::Absent)
    }
}

/// Emit any present Object Lock headers from `lock` onto a read response.
pub(super) fn write_headers(w: &mut HeadWriter<'_>, lock: &ObjectLockState) {
    if let Some(mode) = lock.mode {
        let _: &mut HeadWriter<'_> = w.header("x-amz-object-lock-mode", mode.as_bytes());
    }
    if let Some(secs) = lock.retain_until {
        let formatted = iso8601_utc(secs);
        let _: &mut HeadWriter<'_> = w.header("x-amz-object-lock-retain-until-date", &formatted);
    }
    if let Some(hold) = lock.legal_hold {
        let _: &mut HeadWriter<'_> = w.header("x-amz-object-lock-legal-hold", hold.as_bytes());
    }
}

impl Server {
    /// Enable Object Lock on this server (with optional bucket default retention).
    ///
    /// Automatically enables versioning via [`Self::keep_versions`] if versioning
    /// is not already active, preserving existing version counters.
    pub fn enable_object_lock(&mut self, default_retention: Option<(LockMode, LockPeriod)>) {
        if self.versions.is_none() {
            self.keep_versions();
        }
        self.object_lock = Some(ObjectLockConfig { default_retention });
    }

    /// Whether Object Lock is enabled on this server.
    pub fn object_lock_enabled(&self) -> bool {
        self.object_lock.is_some()
    }

    /// Compute the bucket's default Object Lock state at `now` (if configured).
    pub(super) fn default_lock_state(&self, now: u64) -> ObjectLockState {
        let Some(cfg) = self.object_lock else {
            return ObjectLockState::default();
        };
        let Some((mode, period)) = cfg.default_retention else {
            return ObjectLockState::default();
        };
        let retain_until = match period {
            LockPeriod::Days(d) if d > 0 => Some(now.saturating_add(u64::from(d) * 86_400)),
            LockPeriod::Years(y) if y > 0 => add_utc_years(now, y),
            LockPeriod::Days(_) | LockPeriod::Years(_) => None,
        };
        match retain_until {
            Some(until) => ObjectLockState {
                mode: Some(mode),
                retain_until: Some(until),
                legal_hold: None,
            },
            None => ObjectLockState::default(),
        }
    }

    /// Validate `PUT` / `CopyObject` Object Lock headers and resolve the
    /// resulting [`ObjectLockState`] against `now` and bucket defaults.
    pub(super) fn resolve_put_lock(
        &self,
        now: u64,
        c: &Conn,
        require_integrity: bool,
    ) -> Result<ObjectLockState, S3Error> {
        if self.object_lock.is_none() {
            return Ok(ObjectLockState::default());
        }
        if require_integrity && c.lock_headers.any_sent() && !c.has_integrity_header {
            return Err(invalid_request(
                "Content-MD5 or x-amz-checksum- header is required for Object Lock requests",
            ));
        }
        let legal_hold = match c.lock_headers.legal_hold {
            HeaderVal::Absent => None,
            HeaderVal::Valid(h) => Some(h),
            HeaderVal::Invalid => {
                return Err(invalid_argument("Unknown object lock legal hold status"));
            }
        };
        let (mode, retain_until) = match (c.lock_headers.mode, c.lock_headers.retain_until) {
            (HeaderVal::Invalid, _) => {
                return Err(invalid_argument("Unknown object lock mode"));
            }
            (HeaderVal::Valid(_), HeaderVal::Absent) | (HeaderVal::Absent, HeaderVal::Valid(_)) => {
                return Err(invalid_argument(
                    "x-amz-object-lock-retain-until-date and x-amz-object-lock-mode must both be supplied",
                ));
            }
            (_, HeaderVal::Invalid) => {
                return Err(invalid_argument(
                    "The retain until date must be provided in ISO 8601 format",
                ));
            }
            (HeaderVal::Valid(m), HeaderVal::Valid(until)) => {
                if until <= now {
                    return Err(invalid_argument(
                        "The retain until date must be in the future!",
                    ));
                }
                (Some(m), Some(until))
            }
            (HeaderVal::Absent, HeaderVal::Absent) => {
                let def = self.default_lock_state(now);
                (def.mode, def.retain_until)
            }
        };
        Ok(ObjectLockState {
            mode,
            retain_until,
            legal_hold,
        })
    }

    /// Whether object `slot` may be permanently deleted at `now`.
    pub(super) fn can_delete(&self, slot: usize, now: u64, bypass_governance: bool) -> bool {
        let lock = self.objects[slot].lock;
        if lock.legal_hold == Some(HoldStatus::On) {
            return false;
        }
        match (lock.mode, lock.retain_until) {
            (Some(LockMode::Compliance), Some(until)) if until > now => false,
            (Some(LockMode::Governance), Some(until)) if until > now => bypass_governance,
            _ => true,
        }
    }

    /// Enforce S3 Object Lock retention mutation rules for `slot` at `now`.
    pub(super) fn check_retention_mutation(
        &self,
        slot: usize,
        now: u64,
        bypass_governance: bool,
        new_retention: Option<(LockMode, u64)>,
    ) -> Result<(), S3Error> {
        let lock = self.objects[slot].lock;
        let active = lock.retain_until.filter(|until| *until > now);
        match (lock.mode, active) {
            (Some(LockMode::Compliance), Some(existing_until)) => match new_retention {
                Some((LockMode::Compliance, new_until)) if new_until >= existing_until => Ok(()),
                _ => Err(ACCESS_DENIED),
            },
            (Some(LockMode::Governance), Some(existing_until)) if !bypass_governance => {
                match new_retention {
                    Some((LockMode::Governance, new_until)) if new_until >= existing_until => {
                        Ok(())
                    }
                    _ => Err(ACCESS_DENIED),
                }
            }
            _ => Ok(()),
        }
    }
}
