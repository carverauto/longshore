// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Reading a settings file and the environment over settings. The
//! formats are in [`crate::settings`].

use super::table::{Setting, COUNT, TABLE};
use super::value::parse;
use super::{Settings, SettingsError, SettingsFault, Source, ENV_PREFIX};
use std::ffi::OsStr;

impl Settings {
    /// `text`, a settings file of `name = value` lines, over these
    /// settings. Blank lines and what follows a `#` are skipped. A line
    /// out of form, an unknown name, a value out of form or range, or a
    /// setting given twice refuses the whole file, naming the line.
    /// Whether the settings agree with each other is checked once all of
    /// them are in ([`Settings::with_env`], [`Settings::check`]).
    pub fn with_file(mut self, text: &[u8]) -> Result<Settings, SettingsError> {
        let mut given = [false; COUNT];
        for (n, raw) in text.split(|b| *b == b'\n').enumerate() {
            let source = Source::File {
                line: u32::try_from(n + 1).unwrap_or(u32::MAX),
            };
            let content = raw.split(|b| *b == b'#').next().unwrap_or(raw);
            let line = String::from_utf8_lossy(content);
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let fail =
                |fault, name: &str, value: &str| SettingsError::new(fault, name, value, source);
            let Some((name, value)) = line.split_once('=') else {
                return Err(fail(SettingsFault::Line, line, ""));
            };
            let (name, value) = (name.trim(), value.trim());
            if name.is_empty() {
                return Err(fail(SettingsFault::Line, line, value));
            }
            let s = find(name).ok_or_else(|| fail(SettingsFault::Unknown, name, value))?;
            let at = s.id() as usize;
            if given[at] {
                return Err(fail(SettingsFault::Twice, name, value));
            }
            given[at] = true;
            self.set(s, value, source)?;
        }
        Ok(self)
    }

    /// The environment `vars` over these settings, then the whole
    /// checked ([`Settings::check`]): a variable `LONGSHORE_CACHE_<NAME>`
    /// sets the setting whose name, in upper case with dots as
    /// underscores, is `<NAME>`. Other variables are not the cache's,
    /// and are passed over. A program gives it `std::env::vars_os()`.
    /// An unknown name under the prefix, a value out of form or range, a
    /// variable given twice, or settings that contradict each other are
    /// refused, naming the variable.
    pub fn with_env<I, K, V>(mut self, vars: I) -> Result<Settings, SettingsError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        let mut given = [false; COUNT];
        for (var, value) in vars {
            let var = var.as_ref().to_string_lossy();
            let Some(rest) = var.strip_prefix(ENV_PREFIX) else {
                continue;
            };
            let value = value.as_ref().to_string_lossy();
            let value = value.trim();
            let fail = |fault, name: &str| SettingsError::new(fault, name, value, Source::Env);
            let s = TABLE.iter().find(|s| s.is_env(rest));
            let s = s.ok_or_else(|| fail(SettingsFault::Unknown, &var))?;
            let at = s.id() as usize;
            if given[at] {
                return Err(fail(SettingsFault::Twice, s.name()));
            }
            given[at] = true;
            self.set(s, value, Source::Env)?;
        }
        self.check()?;
        Ok(self)
    }

    /// `value` read as `s`'s, from `source`.
    fn set(&mut self, s: &Setting, value: &str, source: Source) -> Result<(), SettingsError> {
        let parsed =
            parse(s, value).map_err(|fault| SettingsError::new(fault, s.name(), value, source))?;
        let at = s.id() as usize;
        (self.values[at], self.sources[at]) = (parsed, source);
        Ok(())
    }
}

/// The setting named `name`.
pub(super) fn find(name: &str) -> Option<&'static Setting> {
    TABLE.iter().find(|s| s.name() == name)
}
