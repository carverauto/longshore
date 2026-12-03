// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The table of settings: each one's name, unit, default and range, in
//! the order of [`Id`].

use crate::sizes::{
    ANSWER_NS_DEFAULT, FILLS_DEFAULT, HEAD_NS_DEFAULT, PARTS_DEFAULT, STREAM_CHUNKS_DEFAULT,
    STREAM_CHUNKS_MIN, STREAM_CHUNKS_MOST, TICK_NS_DEFAULT, TLS_BUFFER_DEFAULT, TLS_BUFFER_MIN,
    UPLOADS_DEFAULT, UPLOAD_NS_DEFAULT, WINDOW_DEFAULT, WINDOW_MOST,
};
use crate::store::{
    BLOCK_DEFAULT, BLOCK_MIN, BLOCK_MOST, DISK_READS_DEFAULT, DISK_WRITES_DEFAULT, HEADERS_DEFAULT,
    HEADERS_MOST, KEY_MOST,
};
use longshore_s3::sigv4::verify::{ACCESS_KEY_MAX, SECRET_MAX};

/// Nanoseconds in a millisecond, and the longest duration a setting takes:
/// a day.
pub(super) const MS: u64 = 1_000_000;
const DAY: u64 = 24 * 3_600_000 * MS;
const U32: u64 = u32::MAX as u64;

/// What a setting's value counts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    /// A number of things: `16`.
    Count,
    /// Bytes: `65536`, or a whole number of `KiB`, `MiB`, `GiB` or `TiB`.
    Bytes,
    /// A time: a whole number of `ms`, `s`, `m` or `h`; `0` for none.
    Duration,
    /// `true` or `false`.
    Flag,
}

impl Unit {
    /// The unit's name, as the table and [`super::Settings::describe`]
    /// write it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Unit::Count => "count",
            Unit::Bytes => "bytes",
            Unit::Duration => "duration",
            Unit::Flag => "flag",
        }
    }
}

/// Each setting, by its place in [`TABLE`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Id {
    ServeConnections,
    ServeWindow,
    ServeStreamChunks,
    ServeHeadTimeout,
    ServeAnswerTimeout,
    ServeTick,
    ServeTls,
    TlsBuffer,
    StoreMemoryChunks,
    StorePaths,
    StoreKeyMax,
    StoreHeadersMax,
    StoreBlock,
    StoreDiskChunks,
    StoreDrives,
    StoreDiskReads,
    StoreDiskWrites,
    StoreLog,
    StoreLogMost,
    StoreLogScan,
    StoreSave,
    StoreSeed,
    FillsInFlight,
    FillsRoom,
    FillsRaces,
    FillsWaiters,
    FillsAttempts,
    FillsTimeout,
    FillsSeed,
    OriginsCount,
    OriginsConnections,
    OriginsRequests,
    UploadsCount,
    UploadsParts,
    UploadsTimeout,
    KeysCount,
    KeysGrants,
    KeysIdMax,
    KeysSecretMax,
    KeysPrefixMax,
    KeysFileMax,
    KeysReread,
    ModesRules,
    ModesPrefixMax,
}

/// How many settings there are.
pub(crate) const COUNT: usize = Id::ModesPrefixMax as usize + 1;

/// One setting: its name, unit, default and range, and what it means.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Setting {
    id: Id,
    name: &'static str,
    unit: Unit,
    /// `None` for `auto`.
    default: Option<u64>,
    least: u64,
    most: u64,
    power_of_two: bool,
    needs: Option<Id>,
    auto: &'static str,
    meaning: &'static str,
}

const fn of(id: Id, name: &'static str, unit: Unit, default: u64, range: (u64, u64)) -> Setting {
    Setting {
        id,
        name,
        unit,
        default: Some(default),
        least: range.0,
        most: range.1,
        power_of_two: false,
        needs: None,
        auto: "",
        meaning: "",
    }
}

const fn count(id: Id, name: &'static str, default: u64, range: (u64, u64)) -> Setting {
    of(id, name, Unit::Count, default, range)
}

const fn bytes(id: Id, name: &'static str, default: u64, range: (u64, u64)) -> Setting {
    of(id, name, Unit::Bytes, default, range)
}

const fn time(id: Id, name: &'static str, default: u64, range: (u64, u64)) -> Setting {
    of(id, name, Unit::Duration, default, range)
}

const fn flag(id: Id, name: &'static str) -> Setting {
    of(id, name, Unit::Flag, 0, (0, 1))
}

impl Setting {
    const fn means(mut self, meaning: &'static str) -> Setting {
        self.meaning = meaning;
        self
    }

    const fn auto(mut self, auto: &'static str) -> Setting {
        (self.default, self.auto) = (None, auto);
        self
    }

    const fn needs(mut self, id: Id) -> Setting {
        self.needs = Some(id);
        self
    }

    const fn power_of_two(mut self) -> Setting {
        self.power_of_two = true;
        self
    }

    pub(crate) const fn id(&self) -> Id {
        self.id
    }

    /// The setting's name, as a settings file writes it.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// What its value counts.
    #[must_use]
    pub const fn unit(&self) -> Unit {
        self.unit
    }

    /// Its default; `None` for `auto`, worked out from other settings
    /// ([`Setting::auto_meaning`]). A flag's is 0 for `false`.
    #[must_use]
    pub const fn default(&self) -> Option<u64> {
        self.default
    }

    /// The least value it takes, in its unit (nanoseconds for a duration).
    #[must_use]
    pub const fn least(&self) -> u64 {
        self.least
    }

    /// The most it takes.
    #[must_use]
    pub const fn most(&self) -> u64 {
        self.most
    }

    /// Whether its value must be a power of two.
    #[must_use]
    pub const fn is_power_of_two(&self) -> bool {
        self.power_of_two
    }

    /// The setting it has no effect without: given while that one is 0 or
    /// `false`, it is refused.
    #[must_use]
    pub fn needs_name(&self) -> Option<&'static str> {
        self.needs.map(|id| TABLE[id as usize].name)
    }

    pub(crate) const fn needs_id(&self) -> Option<Id> {
        self.needs
    }

    /// What `auto` means for it, if it takes `auto`.
    #[must_use]
    pub const fn auto_meaning(&self) -> Option<&'static str> {
        if self.auto.is_empty() {
            None
        } else {
            Some(self.auto)
        }
    }

    /// What it sets.
    #[must_use]
    pub const fn meaning(&self) -> &'static str {
        self.meaning
    }

    /// The environment variable that sets it: `LONGSHORE_CACHE_` and its
    /// name in upper case, dots as underscores.
    #[must_use]
    pub fn env(&self) -> String {
        let mut var = String::from(super::ENV_PREFIX);
        var.extend(self.name.chars().map(env_char));
        var
    }

    /// Whether `var`, past the prefix, names this setting.
    pub(crate) fn is_env(&self, var: &str) -> bool {
        var.len() == self.name.len() && var.chars().eq(self.name.chars().map(env_char))
    }

    /// Whether `value` is within its range.
    pub(crate) const fn allows(&self, value: u64) -> bool {
        value >= self.least && value <= self.most && (!self.power_of_two || value.is_power_of_two())
    }
}

const fn env_char(c: char) -> char {
    if c == '.' {
        '_'
    } else {
        c.to_ascii_uppercase()
    }
}

/// Every setting, in the order of [`Id`].
pub(crate) const TABLE: [Setting; COUNT] = [
    count(Id::ServeConnections, "serve.connections", 1024, (1, U32))
        .means("client connections served at once"),
    count(
        Id::ServeWindow,
        "serve.window",
        WINDOW_DEFAULT as u64,
        (1, WINDOW_MOST as u64),
    )
    .means("pieces of one answer's body on their way at once"),
    count(
        Id::ServeStreamChunks,
        "serve.stream_chunks",
        STREAM_CHUNKS_DEFAULT as u64,
        (STREAM_CHUNKS_MIN as u64, STREAM_CHUNKS_MOST as u64),
    )
    .means("chunks a body of more than a block holds while it is relayed as it arrives"),
    time(
        Id::ServeHeadTimeout,
        "serve.head_timeout",
        HEAD_NS_DEFAULT,
        (MS, DAY),
    )
    .means("how long a request's head may take to arrive whole"),
    time(
        Id::ServeAnswerTimeout,
        "serve.answer_timeout",
        ANSWER_NS_DEFAULT,
        (MS, DAY),
    )
    .means("how long a send of an answer may go without a completion"),
    time(Id::ServeTick, "serve.tick", TICK_NS_DEFAULT, (MS, DAY))
        .means("how often the cache tells its origins the time and looks at its bounds"),
    flag(Id::ServeTls, "serve.tls").means("serve TLS 1.3 to every client"),
    bytes(
        Id::TlsBuffer,
        "tls.buffer",
        TLS_BUFFER_DEFAULT as u64,
        (TLS_BUFFER_MIN as u64, U32),
    )
    .needs(Id::ServeTls)
    .means("each of a connection's two TLS buffers, when the large class is the cache's"),
    count(Id::StoreMemoryChunks, "store.memory_chunks", 1024, (1, U32))
        .means("chunks of the memory tier, one block each"),
    count(Id::StorePaths, "store.paths", 16_384, (1, U32)).means("objects known at once"),
    bytes(
        Id::StoreKeyMax,
        "store.key_max",
        KEY_MOST as u64,
        (1, KEY_MOST as u64),
    )
    .means("the longest object key cached"),
    bytes(
        Id::StoreHeadersMax,
        "store.headers_max",
        HEADERS_DEFAULT as u64,
        (0, HEADERS_MOST as u64),
    )
    .auto("4KiB, or what an answer buffer holds beside its own fields if less")
    .means("bytes of the headers describing an object kept for each path"),
    bytes(
        Id::StoreBlock,
        "store.block",
        BLOCK_DEFAULT as u64,
        (BLOCK_MIN as u64, BLOCK_MOST as u64),
    )
    .power_of_two()
    .means("bytes of a block, and of a chunk"),
    count(Id::StoreDiskChunks, "store.disk_chunks", 0, (0, U32))
        .means("chunks of the disk tier; 0 for none"),
    count(Id::StoreDrives, "store.drives", 1, (1, U32))
        .needs(Id::StoreDiskChunks)
        .means("cache files of the disk tier, one a drive"),
    count(
        Id::StoreDiskReads,
        "store.disk_reads",
        DISK_READS_DEFAULT as u64,
        (1, U32),
    )
    .needs(Id::StoreDiskChunks)
    .means("reads of the disk tier in flight at once"),
    count(
        Id::StoreDiskWrites,
        "store.disk_writes",
        DISK_WRITES_DEFAULT as u64,
        (1, U32),
    )
    .needs(Id::StoreDiskChunks)
    .means("writes to the disk tier in flight at once"),
    flag(Id::StoreLog, "store.log")
        .needs(Id::StoreDiskChunks)
        .means("keep a log of the disk tier, to find its blocks after a restart"),
    bytes(Id::StoreLogMost, "store.log_most", 0, (0, u64::MAX))
        .auto("sixteen blocks")
        .needs(Id::StoreLog)
        .means("the length past which the log is rewritten; 0 for never"),
    count(Id::StoreLogScan, "store.log_scan", 256, (1, U32))
        .needs(Id::StoreLog)
        .means("chunks a rewrite of the log looks at in one poll"),
    flag(Id::StoreSave, "store.save")
        .needs(Id::StoreLog)
        .means("keep room on disk to save the memory tier at a planned stop"),
    count(Id::StoreSeed, "store.seed", 0, (0, u64::MAX)).means("what the store's tables hash with"),
    count(
        Id::FillsInFlight,
        "fills.in_flight",
        FILLS_DEFAULT as u64,
        (1, U32),
    )
    .means("fetches from the origins in flight at once"),
    count(Id::FillsRoom, "fills.room", FILLS_DEFAULT as u64, (0, U32))
        .means("fetches that wait for one in flight to end"),
    count(Id::FillsRaces, "fills.races", 2, (0, U32))
        .means("second fetches of slow ones in flight at once"),
    count(Id::FillsWaiters, "fills.waiters", 0, (1, U32))
        .auto("serve.connections times serve.window")
        .means("requests waiting for fetches at once"),
    count(Id::FillsAttempts, "fills.attempts", 0, (1, U32))
        .auto("as many as the origin's store sends")
        .means("requests sent to the origin for one fetch"),
    time(Id::FillsTimeout, "fills.timeout", 0, (0, DAY))
        .means("how long each request to the origin may take; 0 for the store's own bound"),
    count(Id::FillsSeed, "fills.seed", 0, (0, u64::MAX)).means("what spreads the claims' keys"),
    count(Id::OriginsCount, "origins.count", 0, (0, u16::MAX as u64))
        .means("origins, each an S3 store"),
    count(
        Id::OriginsConnections,
        "origins.connections",
        0,
        (1, U32 / 3),
    )
    .auto("origins.requests")
    .needs(Id::OriginsCount)
    .means("connections of each origin's HTTP client"),
    count(Id::OriginsRequests, "origins.requests", 64, (1, U32))
        .needs(Id::OriginsCount)
        .means("operations each origin's store takes at once: the fills' and the relayed calls"),
    count(
        Id::UploadsCount,
        "uploads.count",
        UPLOADS_DEFAULT as u64,
        (0, U32),
    )
    .means("multipart uploads whose parts are kept at once"),
    count(
        Id::UploadsParts,
        "uploads.parts",
        PARTS_DEFAULT as u64,
        (0, 10_000),
    )
    .needs(Id::UploadsCount)
    .means("parts kept of each upload"),
    time(
        Id::UploadsTimeout,
        "uploads.timeout",
        UPLOAD_NS_DEFAULT,
        (MS, DAY),
    )
    .needs(Id::UploadsCount)
    .means("how long a kept upload may go without a part or its end"),
    count(Id::KeysCount, "keys.count", 64, (1, U32)).means("access keys the key table holds"),
    count(Id::KeysGrants, "keys.grants", 16, (1, U32)).means("grants of each key"),
    bytes(
        Id::KeysIdMax,
        "keys.id_max",
        ACCESS_KEY_MAX as u64,
        (1, ACCESS_KEY_MAX as u64),
    )
    .means("the longest access key id"),
    bytes(
        Id::KeysSecretMax,
        "keys.secret_max",
        SECRET_MAX as u64,
        (1, SECRET_MAX as u64),
    )
    .means("the longest secret"),
    bytes(
        Id::KeysPrefixMax,
        "keys.prefix_max",
        KEY_MOST as u64,
        (0, u16::MAX as u64),
    )
    .means("the longest prefix a grant names"),
    bytes(Id::KeysFileMax, "keys.file_max", 64 << 10, (1, U32)).means("the longest key file read"),
    time(Id::KeysReread, "keys.reread", 60_000 * MS, (MS, DAY))
        .means("how long after one read of the key file the next starts"),
    count(Id::ModesRules, "modes.rules", 64, (1, U32)).means("rules the mode table holds"),
    bytes(
        Id::ModesPrefixMax,
        "modes.prefix_max",
        KEY_MOST as u64,
        (0, KEY_MOST as u64),
    )
    .means("the longest prefix a rule names"),
];

// Each setting is at its own place.
const _: () = {
    let mut i = 0;
    while i < COUNT {
        assert!(TABLE[i].id as usize == i);
        i += 1;
    }
};
