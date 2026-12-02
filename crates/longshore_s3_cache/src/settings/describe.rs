// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Every setting written out as a settings file: its effective value,
//! default, unit, range and source.

use super::table::{Setting, TABLE};
use super::value::{Range, Shown};
use super::{Settings, Source};
use core::fmt;

/// Every setting, as a settings file: see [`Settings::describe`].
#[derive(Clone, Copy, Debug)]
pub struct Describe<'a> {
    settings: &'a Settings,
}

impl Settings {
    /// Every setting, written as a settings file that reads back to these
    /// settings (`--print-settings`): above each, a comment of what it
    /// sets, its unit, range, default and where its value came from; a
    /// setting given is a line `name = value`, and one at its default is
    /// the same line commented out, so that the file follows the
    /// defaults where it was not given. Write it with `{}`.
    #[must_use]
    pub const fn describe(&self) -> Describe<'_> {
        Describe { settings: self }
    }
}

impl fmt::Display for Describe<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "# The settings of a longshore cache: `name = value` lines."
        )?;
        writeln!(
            f,
            "# Each may also be given as LONGSHORE_CACHE_<NAME> in the environment,"
        )?;
        writeln!(
            f,
            "# which wins over the file. A setting at its default is commented out."
        )?;
        for s in &TABLE {
            writeln!(f)?;
            self.one(f, s)?;
        }
        Ok(())
    }
}

impl Describe<'_> {
    fn one(self, f: &mut fmt::Formatter<'_>, s: &Setting) -> fmt::Result {
        let at = s.id() as usize;
        let given = self.settings.values[at];
        let shown = |value| Shown {
            unit: s.unit(),
            value,
        };
        writeln!(f, "# {}: {}.", s.name(), s.meaning())?;
        write!(
            f,
            "#   {}, {}; default {}",
            s.unit().name(),
            Range(s),
            shown(s.default())
        )?;
        if let Some(auto) = s.auto_meaning() {
            write!(f, " ({auto})")?;
        }
        if let Some(needs) = s.needs_name() {
            write!(f, "; needs {needs}")?;
        }
        writeln!(f, ".")?;
        let effective = self.settings.effective(s.id());
        if given.is_none() {
            writeln!(f, "#   now {}.", shown(Some(effective)))?;
        }
        let source = self.settings.sources[at];
        match source {
            Source::Default => writeln!(f, "# {} = {}", s.name(), shown(given)),
            Source::File { line } => {
                writeln!(f, "#   from the settings file, line {line}.")?;
                writeln!(f, "{} = {}", s.name(), shown(given))
            }
            Source::Env => {
                writeln!(f, "#   from the environment, {}.", s.env())?;
                writeln!(f, "{} = {}", s.name(), shown(given))
            }
        }
    }
}
