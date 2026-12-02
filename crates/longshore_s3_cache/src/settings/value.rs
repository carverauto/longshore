// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A setting's value as text: read in its unit, and written back so that
//! it reads the same.

use super::table::{Setting, Unit, MS};
use super::SettingsFault;
use core::fmt;

/// The multiples of a byte, largest first.
const BYTES: [(&str, u64); 4] = [
    ("TiB", 1 << 40),
    ("GiB", 1 << 30),
    ("MiB", 1 << 20),
    ("KiB", 1 << 10),
];

/// The units of a duration, in nanoseconds, largest first.
const TIMES: [(&str, u64); 4] = [
    ("h", 3_600_000 * MS),
    ("m", 60_000 * MS),
    ("s", 1_000 * MS),
    ("ms", MS),
];

/// `text`, trimmed, as a value of `s`: `None` for `auto`. A value out of
/// form is [`SettingsFault::Malformed`]; one out of the range,
/// [`SettingsFault::Range`].
pub(super) fn parse(s: &Setting, text: &str) -> Result<Option<u64>, SettingsFault> {
    if text == "auto" && s.auto_meaning().is_some() {
        return Ok(None);
    }
    let value = match s.unit() {
        Unit::Flag => match text {
            "false" => Some(0),
            "true" => Some(1),
            _ => None,
        },
        Unit::Count => whole(text),
        Unit::Bytes => scaled(text, &BYTES, true),
        Unit::Duration => scaled(text, &TIMES, false),
    };
    let value = value.ok_or(SettingsFault::Malformed)?;
    if s.allows(value) {
        Ok(Some(value))
    } else {
        Err(SettingsFault::Range)
    }
}

/// A decimal number that fits a `u64`, of digits only.
fn whole(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.bytes().try_fold(0u64, |n, d| {
        n.checked_mul(10)?.checked_add(u64::from(d - b'0'))
    })
}

/// A number and one of `units`, spaces allowed between them; a bare
/// number is of ones where `bare`, and else only 0.
fn scaled(text: &str, units: &[(&str, u64)], bare: bool) -> Option<u64> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let (number, unit) = text.split_at(digits);
    let n = whole(number)?;
    let unit = unit.trim_start();
    if unit.is_empty() {
        return (bare || n == 0).then_some(n);
    }
    let (_, each) = units.iter().find(|(name, _)| *name == unit)?;
    n.checked_mul(*each)
}

/// A value of `unit` as a settings file writes it: `auto` for `None`;
/// bytes and durations in the largest unit they are a whole number of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Shown {
    pub(super) unit: Unit,
    pub(super) value: Option<u64>,
}

impl fmt::Display for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some(v) = self.value else {
            return f.write_str("auto");
        };
        let exact = |units: &[(&'static str, u64)]| {
            units
                .iter()
                .find(|(_, each)| v != 0 && v % each == 0)
                .map(|(name, each)| (v / each, *name))
        };
        match self.unit {
            Unit::Flag => f.write_str(if v == 0 { "false" } else { "true" }),
            Unit::Count => write!(f, "{v}"),
            Unit::Bytes => match exact(&BYTES) {
                Some((n, name)) => write!(f, "{n}{name}"),
                None => write!(f, "{v}"),
            },
            // Every duration read is a whole number of milliseconds.
            Unit::Duration => match exact(&TIMES) {
                Some((n, name)) => write!(f, "{n}{name}"),
                None if v == 0 => f.write_str("0s"),
                None => write!(f, "{}ms", v / MS),
            },
        }
    }
}

/// The range of `s`, as the table and a refusal write it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Range<'a>(pub(super) &'a Setting);

impl fmt::Display for Range<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = self.0;
        if s.unit() == Unit::Flag {
            return f.write_str("true or false");
        }
        let shown = |value| Shown {
            unit: s.unit(),
            value: Some(value),
        };
        write!(f, "{} to {}", shown(s.least()), shown(s.most()))?;
        if s.is_power_of_two() {
            f.write_str(", a power of two")?;
        }
        Ok(())
    }
}
