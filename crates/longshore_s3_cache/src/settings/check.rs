// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Whether the settings agree with each other, as far as the plan can
//! tell without the backend's `Limits`.

use super::table::{Id, TABLE};
use super::value::Shown;
use super::{Settings, SettingsError, SettingsFault, Source};

/// Two settings the plan would refuse together, and why.
type Clash = (Id, Id, &'static str);

impl Settings {
    /// Refuses a setting given while the one it has no effect without is
    /// 0 or `false` ([`SettingsFault::Unused`]), and settings the plan
    /// would refuse together ([`SettingsFault::Contradiction`]), naming
    /// the one given last. [`Settings::with_env`] checks; a program that
    /// reads no environment calls this once its file is in.
    pub fn check(&self) -> Result<(), SettingsError> {
        for s in &TABLE {
            let at = s.id() as usize;
            let Some(needs) = s.needs_id() else {
                continue;
            };
            if self.sources[at] != Source::Default && !self.on(needs) {
                let need = TABLE[needs as usize].name();
                return Err(self.error(SettingsFault::Unused, s.id()).against(need, ""));
            }
        }
        match self.clash() {
            Some((one, two, why)) => {
                let (first, second) =
                    if rank(self.sources[one as usize]) >= rank(self.sources[two as usize]) {
                        (one, two)
                    } else {
                        (two, one)
                    };
                let other = TABLE[second as usize].name();
                Err(self
                    .error(SettingsFault::Contradiction, first)
                    .against(other, why))
            }
            None => Ok(()),
        }
    }

    /// The first two settings the plan would refuse together.
    fn clash(&self) -> Option<Clash> {
        let overflows = |n: Option<u32>| n.is_none();
        let (conns, window) = (self.u32(Id::ServeConnections), self.u32(Id::ServeWindow));
        let ops = window
            .checked_add(1)
            .and_then(|each| conns.checked_mul(each))
            .and_then(|n| n.checked_add(3));
        if overflows(ops) {
            return Some((Id::ServeConnections, Id::ServeWindow, CONNS));
        }
        let (uploads, parts) = (self.u32(Id::UploadsCount), self.u32(Id::UploadsParts));
        if overflows(uploads.checked_mul(parts)) {
            return Some((Id::UploadsParts, Id::UploadsCount, PARTS));
        }
        let (disk, memory) = (
            self.u32(Id::StoreDiskChunks),
            self.u32(Id::StoreMemoryChunks),
        );
        if disk > 0 && self.u32(Id::StoreDrives) > disk {
            return Some((Id::StoreDrives, Id::StoreDiskChunks, DRIVES));
        }
        if self.on(Id::StoreSave) && disk < memory {
            return Some((Id::StoreSave, Id::StoreDiskChunks, SAVE));
        }
        self.origins_clash()
    }

    fn origins_clash(&self) -> Option<Clash> {
        let origins = self.u32(Id::OriginsCount);
        if origins == 0 {
            return None;
        }
        let fills = self
            .u32(Id::FillsInFlight)
            .saturating_add(self.u32(Id::FillsRaces));
        if self.u32(Id::OriginsRequests) < fills {
            return Some((Id::OriginsRequests, Id::FillsInFlight, REQUESTS));
        }
        let conns = self.u32(Id::OriginsConnections);
        if conns > u32::MAX / 3
            || origins
                .checked_mul(conns)
                .and_then(|n| n.checked_mul(3))
                .is_none()
        {
            return Some((Id::OriginsConnections, Id::OriginsCount, ORIGIN_CONNS));
        }
        None
    }

    /// An error of `fault` naming setting `id`, as it was given.
    fn error(&self, fault: SettingsFault, id: Id) -> SettingsError {
        let s = &TABLE[id as usize];
        let at = id as usize;
        let shown = Shown {
            unit: s.unit(),
            value: self.values[at],
        };
        SettingsError::new(fault, s.name(), &shown.to_string(), self.sources[at])
    }
}

/// Which of two sources was given last: the environment, then the later
/// line of the file, then the default.
fn rank(source: Source) -> u64 {
    match source {
        Source::Default => 0,
        Source::File { line } => u64::from(line),
        Source::Env => u64::MAX,
    }
}

const CONNS: &str = "each connection's operations, a window's and one more, overflow a u32";
const PARTS: &str = "the parts kept of all uploads overflow a u32";
const DRIVES: &str = "the disk tier has fewer chunks than drives";
const SAVE: &str = "a save needs a disk tier of at least as many chunks as the memory tier";
const REQUESTS: &str =
    "each origin's store must take as many operations as the fills, in flight and raced, have at it";
const ORIGIN_CONNS: &str = "the origins' connections, three operations each, overflow a u32";
