// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Reading a mode file into a table. The format is in [`crate::modes`].

use super::{Mode, Modes};

/// Nanoseconds in a millisecond, a second, a minute and an hour.
const MS: u64 = 1_000_000;
const UNITS: [(&[u8], u64); 4] = [
    (b"ms", MS),
    (b"s", 1_000 * MS),
    (b"m", 60_000 * MS),
    (b"h", 3_600_000 * MS),
];

/// Why a rule was not taken into the table.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ModeFault {
    /// A rule without its mode, or with words after it.
    Line,
    /// `ORIGIN:PREFIX` out of form: no `:`, an origin that is no number
    /// of a `u16`, or a `%` not followed by two hex digits.
    Rule,
    /// A prefix longer than the table holds.
    Prefix,
    /// A mode that is none of those there are, or a `ttl` whose period
    /// is out of form, none, or more than a `u64` of nanoseconds.
    Mode,
    /// More rules than the table holds.
    Rules,
    /// A prefix of one origin given twice.
    Twice,
}

/// A mode file refused: what, and on which line.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ModeFileError {
    line: u32,
    fault: ModeFault,
}

impl ModeFileError {
    /// The line, from 1.
    #[must_use]
    pub const fn line(&self) -> u32 {
        self.line
    }

    /// What was wrong.
    #[must_use]
    pub const fn fault(&self) -> ModeFault {
        self.fault
    }
}

impl Modes {
    /// The rules of the mode file `text`, in place of those the table
    /// had. A file refused leaves the table empty: nothing is cached.
    /// Allocates nothing.
    pub fn load(&mut self, text: &[u8]) -> Result<(), ModeFileError> {
        self.clear();
        let read = self.read(text);
        if read.is_err() {
            self.clear();
        }
        read
    }

    fn read(&mut self, text: &[u8]) -> Result<(), ModeFileError> {
        for (n, raw) in text.split(|b| *b == b'\n').enumerate() {
            let line = u32::try_from(n + 1).unwrap_or(u32::MAX);
            let fail = |fault| ModeFileError { line, fault };
            let content = raw.strip_suffix(b"\r").unwrap_or(raw);
            let mut words = content
                .split(|b| *b == b' ' || *b == b'\t')
                .filter(|word| !word.is_empty());
            let Some(rule) = words.next() else {
                continue;
            };
            if rule.starts_with(b"#") {
                continue;
            }
            let (Some(mode), None) = (words.next(), words.next()) else {
                return Err(fail(ModeFault::Line));
            };
            self.rule(rule, mode).map_err(fail)?;
        }
        Ok(())
    }

    /// The rule `ORIGIN:PREFIX` with the mode `mode`, added.
    fn rule(&mut self, rule: &[u8], mode: &[u8]) -> Result<(), ModeFault> {
        let colon = rule.iter().position(|b| *b == b':');
        let (origin, prefix) = rule.split_at(colon.ok_or(ModeFault::Rule)?);
        let origin = number(origin).ok_or(ModeFault::Rule)?;
        let mode = parse_mode(mode).ok_or(ModeFault::Mode)?;
        let len = decode(&prefix[1..], self.next_slot()?)?;
        self.insert(origin, len as u32, mode)
    }
}

/// A mode as the file writes it.
fn parse_mode(word: &[u8]) -> Option<Mode> {
    match word {
        b"immutable" => Some(Mode::Immutable),
        b"through" => Some(Mode::Through),
        b"validate" => Some(Mode::Validate),
        _ => {
            let period = word.strip_prefix(b"ttl=")?;
            let digits = period.iter().take_while(|b| b.is_ascii_digit()).count();
            let (count, unit) = period.split_at(digits);
            let (_, each) = UNITS.iter().find(|(name, _)| *name == unit)?;
            let count = whole(count)?;
            let period_ns = count.checked_mul(*each).filter(|ns| *ns > 0)?;
            Some(Mode::Ttl { period_ns })
        }
    }
}

/// A decimal number of at most nineteen digits, which fits a `u64`.
fn whole(digits: &[u8]) -> Option<u64> {
    if digits.is_empty() || digits.len() > 19 {
        return None;
    }
    let add = |n: u64, d: &u8| n * 10 + u64::from(d - b'0');
    Some(digits.iter().fold(0, add))
}

/// A decimal origin number that fits a `u16`.
fn number(digits: &[u8]) -> Option<u16> {
    if !digits.iter().all(u8::is_ascii_digit) || digits.len() > 5 {
        return None;
    }
    u16::try_from(whole(digits)?).ok()
}

/// `prefix` with each `%XX` read as the byte it names, into `out`.
/// Returns the length.
fn decode(prefix: &[u8], out: &mut [u8]) -> Result<usize, ModeFault> {
    let hex = |b: u8| char::from(b).to_digit(16).map(|d| d as u8);
    let (mut n, mut at) = (0, 0);
    while let Some(&b) = prefix.get(at) {
        let byte = if b == b'%' {
            let pair = prefix.get(at + 1..at + 3).ok_or(ModeFault::Rule)?;
            at += 3;
            hex(pair[0])
                .zip(hex(pair[1]))
                .map(|(high, low)| high << 4 | low)
                .ok_or(ModeFault::Rule)?
        } else {
            at += 1;
            b
        };
        *out.get_mut(n).ok_or(ModeFault::Prefix)? = byte;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;
