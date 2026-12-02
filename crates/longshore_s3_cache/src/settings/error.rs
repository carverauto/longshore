// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Why settings were refused, and where.

use super::table::TABLE;
use super::value::Range;
use super::Source;
use core::fmt;

/// What was wrong with a setting.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SettingsFault {
    /// A line of the file that is not `name = value`.
    Line,
    /// A name, or a `LONGSHORE_CACHE_` variable, of no setting.
    Unknown,
    /// A value out of its unit's form, or too large for any.
    Malformed,
    /// A value outside the setting's range.
    Range,
    /// A setting given twice in one file, or one variable twice.
    Twice,
    /// A setting that contradicts another
    /// ([`SettingsError::other`]): the plan would refuse the two.
    Contradiction,
    /// A setting given while the one it has no effect without
    /// ([`SettingsError::other`]) is 0 or `false`.
    Unused,
}

/// Settings refused: what, which setting, and where it was given.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SettingsError {
    fault: SettingsFault,
    name: String,
    value: String,
    source: Source,
    other: Option<&'static str>,
    why: &'static str,
}

impl SettingsError {
    pub(super) fn new(fault: SettingsFault, name: &str, value: &str, source: Source) -> Self {
        SettingsError {
            fault,
            name: String::from(name),
            value: String::from(value),
            source,
            other: None,
            why: "",
        }
    }

    pub(super) fn against(mut self, other: &'static str, why: &'static str) -> Self {
        (self.other, self.why) = (Some(other), why);
        self
    }

    /// What was wrong.
    #[must_use]
    pub const fn fault(&self) -> SettingsFault {
        self.fault
    }

    /// The setting's name; for [`SettingsFault::Unknown`] and
    /// [`SettingsFault::Line`], the name or the line as given.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The value as given; empty where there was none.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }

    /// Where it was given: a line of the file, or the environment.
    #[must_use]
    pub const fn source(&self) -> Source {
        self.source
    }

    /// The setting it contradicts, or the one it has no effect without.
    #[must_use]
    pub const fn other(&self) -> Option<&'static str> {
        self.other
    }

    /// The line of the file, from 1; `None` for the environment.
    #[must_use]
    pub const fn line(&self) -> Option<u32> {
        match self.source {
            Source::File { line } => Some(line),
            Source::Default | Source::Env => None,
        }
    }
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let known = TABLE.iter().find(|s| s.name() == self.name);
        match (self.source, known) {
            (Source::File { line }, _) => write!(f, "settings file, line {line}: ")?,
            (Source::Env, Some(s)) => write!(f, "environment, {}: ", s.env())?,
            (Source::Env, None) => f.write_str("environment: ")?,
            (Source::Default, _) => f.write_str("defaults: ")?,
        }
        let (name, value) = (&self.name, &self.value);
        let other = self.other.unwrap_or("");
        match (self.fault, known) {
            (SettingsFault::Line, _) => write!(f, "`{name}` is not `name = value`"),
            (SettingsFault::Unknown, _) => write!(f, "`{name}` is no setting"),
            (SettingsFault::Malformed, Some(s)) => {
                write!(f, "{name} = `{value}`: not a {} value", s.unit().name())
            }
            (SettingsFault::Range, Some(s)) => {
                write!(f, "{name} = {value}: outside {}", Range(s))
            }
            (SettingsFault::Twice, _) => write!(f, "{name} is given twice"),
            (SettingsFault::Contradiction, _) => {
                write!(f, "{name} = {value} contradicts {other}: {}", self.why)
            }
            (SettingsFault::Unused, _) => {
                write!(f, "{name} has no effect while {other} is 0 or false")
            }
            (SettingsFault::Malformed | SettingsFault::Range, None) => {
                write!(f, "{name} = `{value}` refused")
            }
        }
    }
}

impl std::error::Error for SettingsError {}
