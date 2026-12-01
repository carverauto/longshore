// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Settings: every count, size and bound a cache is planned with, at its
//! default unless a settings file or the environment overrides it.
//!
//! # The settings file
//!
//! One setting a line, `name = value`, with spaces around the `=` or
//! none. Blank lines are skipped, and so is everything from a `#` to the
//! end of its line. The program chooses where the file is and reads it;
//! [`Settings::with_file`] takes its bytes.
//!
//! ```text
//! # A cache of 8 GiB in memory and 1 TiB on two drives, kept across restarts.
//! serve.connections = 4096
//! store.memory_chunks = 8192
//! store.disk_chunks = 1048576
//! store.drives = 2
//! store.log = true
//! store.save = true
//! fills.in_flight = 32      # and as many waiting
//! fills.room = 32
//! origins.count = 1
//! ```
//!
//! A count is a decimal number. Bytes are a number, or a whole number of
//! `KiB`, `MiB`, `GiB` or `TiB` (`64KiB`, `1 MiB`). A duration is a whole
//! number of `ms`, `s`, `m` or `h` (`250ms`, `20s`), or `0` for none where
//! the setting takes none. A flag is `true` or `false`. A setting whose
//! default is `auto` takes `auto` too, which works it out from others.
//!
//! # Precedence
//!
//! Defaults, then the file, then the environment: a variable
//! `LONGSHORE_CACHE_<NAME>`, the name in upper case with dots as
//! underscores (`LONGSHORE_CACHE_FILLS_IN_FLIGHT=16`), wins over the file.
//! Nothing is passed over: an unknown name, a value out of form or out of
//! its range, a setting given twice in the file, a setting given while
//! the one it needs is 0 or `false`, and settings the plan would refuse
//! together are each refused with a [`SettingsError`] naming the setting,
//! the line or the variable, and the other setting where there is one.
//! What the plan can tell only from the backend's `Limits` (a block that
//! is not a multiple of the backend's, a pool that overflows) is still
//! refused by [`crate::CacheConfig::plan`].
//!
//! # Every setting
//!
//! The defaults are the builders' own ([`crate::CacheSizes`],
//! [`crate::store::StoreSizes`], [`crate::fill::FillSizes`],
//! [`crate::keys::KeysSizes`], [`crate::modes::ModesSizes`]), but for the
//! counts those take as arguments, which have none there:
//! `serve.connections`, `store.memory_chunks`, `store.paths`,
//! `keys.count`, `keys.grants` and `modes.rules`; and `origins.requests`,
//! which is the S3 store's own (`longshore_s3::s3::Config`). A
//! duration's range is in milliseconds to a day.
//!
//! | name | default | unit | range | what it sets |
//! |---|---|---|---|---|
//! | `serve.connections` | 1024 | count | 1 to 4294967295 | client connections served at once |
//! | `serve.window` | 4 | count | 1 to 16 | pieces of one answer's body on their way at once |
//! | `serve.stream_chunks` | 4 | count | 2 to 16 | chunks a body of more than a block holds while it is relayed as it arrives |
//! | `serve.head_timeout` | 20s | duration | 1ms to 24h | how long a request's head may take to arrive whole |
//! | `serve.answer_timeout` | 20s | duration | 1ms to 24h | how long a send of an answer may go without a completion |
//! | `serve.tick` | 10ms | duration | 1ms to 24h | how often the cache tells its origins the time and looks at its bounds |
//! | `serve.tls` | false | flag | true or false | serve TLS 1.3 to every client |
//! | `tls.buffer` | 64KiB | bytes | 33324 to 4294967295 | each of a connection's two TLS buffers, when the large class is the cache's |
//! | `store.memory_chunks` | 1024 | count | 1 to 4294967295 | chunks of the memory tier, one block each |
//! | `store.paths` | 16384 | count | 1 to 4294967295 | objects known at once |
//! | `store.key_max` | 1KiB | bytes | 1 to 1KiB | the longest object key cached |
//! | `store.headers_max` | auto | bytes | 0 to 60KiB | bytes of the headers describing an object kept for each path; `auto`: 4KiB, or what an answer buffer holds beside its own fields if less |
//! | `store.block` | 1MiB | bytes | 64KiB to 16MiB, a power of two | bytes of a block, and of a chunk |
//! | `store.disk_chunks` | 0 | count | 0 to 4294967295 | chunks of the disk tier; 0 for none |
//! | `store.drives` | 1 | count | 1 to 4294967295 | cache files of the disk tier, one a drive |
//! | `store.disk_reads` | 16 | count | 1 to 4294967295 | reads of the disk tier in flight at once |
//! | `store.disk_writes` | 8 | count | 1 to 4294967295 | writes to the disk tier in flight at once |
//! | `store.log` | false | flag | true or false | keep a log of the disk tier, to find its blocks after a restart |
//! | `store.log_most` | auto | bytes | 0 to 18446744073709551615 | the length past which the log is rewritten; 0 for never; `auto`: sixteen blocks |
//! | `store.log_scan` | 256 | count | 1 to 4294967295 | chunks a rewrite of the log looks at in one poll |
//! | `store.save` | false | flag | true or false | keep room on disk to save the memory tier at a planned stop |
//! | `store.seed` | 0 | count | 0 to 18446744073709551615 | what the store's tables hash with |
//! | `fills.in_flight` | 8 | count | 1 to 4294967295 | fetches from the origins in flight at once |
//! | `fills.room` | 8 | count | 0 to 4294967295 | fetches that wait for one in flight to end |
//! | `fills.races` | 2 | count | 0 to 4294967295 | second fetches of slow ones in flight at once |
//! | `fills.waiters` | auto | count | 1 to 4294967295 | requests waiting for fetches at once; `auto`: `serve.connections` times `serve.window` |
//! | `fills.attempts` | auto | count | 1 to 4294967295 | requests sent to the origin for one fetch; `auto`: as many as the origin's store sends |
//! | `fills.timeout` | 0s | duration | 0s to 24h | how long each request to the origin may take; 0 for the store's own bound |
//! | `fills.seed` | 0 | count | 0 to 18446744073709551615 | what spreads the claims' keys |
//! | `origins.count` | 0 | count | 0 to 65535 | origins, each an S3 store |
//! | `origins.connections` | auto | count | 1 to 1431655765 | connections of each origin's HTTP client; `auto`: `origins.requests`, a connection a request |
//! | `origins.requests` | 64 | count | 1 to 4294967295 | operations each origin's store takes at once: the fills' and the relayed calls |
//! | `uploads.count` | 4 | count | 0 to 4294967295 | multipart uploads whose parts are kept at once |
//! | `uploads.parts` | 16 | count | 0 to 10000 | parts kept of each upload |
//! | `uploads.timeout` | 1m | duration | 1ms to 24h | how long a kept upload may go without a part or its end |
//! | `keys.count` | 64 | count | 1 to 4294967295 | access keys the key table holds |
//! | `keys.grants` | 16 | count | 1 to 4294967295 | grants of each key |
//! | `keys.id_max` | 128 | bytes | 1 to 128 | the longest access key id |
//! | `keys.secret_max` | 128 | bytes | 1 to 128 | the longest secret |
//! | `keys.prefix_max` | 1KiB | bytes | 0 to 65535 | the longest prefix a grant names |
//! | `keys.file_max` | 64KiB | bytes | 1 to 4294967295 | the longest key file read |
//! | `keys.reread` | 1m | duration | 1ms to 24h | how long after one read of the key file the next starts |
//! | `modes.rules` | 64 | count | 1 to 4294967295 | rules the mode table holds |
//! | `modes.prefix_max` | 1KiB | bytes | 0 to 1KiB | the longest prefix a rule names |
//!
//! # Use
//!
//! ```text
//! Settings::defaults()                    every setting at its default
//!     .with_file(&text)?                  a settings file the program read, over them
//!     .with_env(std::env::vars_os())?     LONGSHORE_CACHE_<NAME> over both, then the whole checked
//! settings.sizes()                        the CacheSizes to plan with
//! settings.limits(base)                   the Limits to plan over: the TLS buffers' size
//! settings.keys_sizes()                   the key table's KeysSizes
//! settings.modes_sizes()                  the mode table's ModesSizes
//! settings.describe()                     every setting as a settings file (--print-settings)
//! ```

mod check;
mod describe;
mod error;
mod plan;
mod read;
mod table;
mod value;

pub use describe::Describe;
pub use error::{SettingsError, SettingsFault};
pub use table::{Setting, Unit};

use crate::store::HEADERS_DEFAULT;
use table::{Id, COUNT, TABLE};

/// What every variable that sets a setting begins with.
pub const ENV_PREFIX: &str = "LONGSHORE_CACHE_";

/// Where a setting's value came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// Its default.
    Default,
    /// A line of the settings file.
    File {
        /// The line, from 1.
        line: u32,
    },
    /// A `LONGSHORE_CACHE_` variable of the environment.
    Env,
}

/// The value of every setting, and where each came from. Plain values,
/// made at start; nothing of it is used on the data path.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Settings {
    /// `None` for `auto`.
    values: [Option<u64>; COUNT],
    sources: [Source; COUNT],
}

impl Default for Settings {
    fn default() -> Settings {
        Settings::defaults()
    }
}

impl Settings {
    /// Every setting at its default.
    #[must_use]
    pub fn defaults() -> Settings {
        Settings {
            values: TABLE.map(|s| s.default()),
            sources: [Source::Default; COUNT],
        }
    }

    /// Every setting there is, in the order [`Settings::describe`]
    /// writes them.
    #[must_use]
    pub fn table() -> &'static [Setting] {
        &TABLE
    }

    /// The value of setting `name`, `auto` worked out; nanoseconds for a
    /// duration, 0 or 1 for a flag. `None` for no setting.
    #[must_use]
    pub fn value(&self, name: &str) -> Option<u64> {
        read::find(name).map(|s| self.effective(s.id()))
    }

    /// Whether setting `name` is `auto`. `None` for no setting.
    #[must_use]
    pub fn is_auto(&self, name: &str) -> Option<bool> {
        read::find(name).map(|s| self.values[s.id() as usize].is_none())
    }

    /// Where the value of setting `name` came from. `None` for no setting.
    #[must_use]
    pub fn source(&self, name: &str) -> Option<Source> {
        read::find(name).map(|s| self.sources[s.id() as usize])
    }

    /// The value of `id`, `auto` worked out as the plan would.
    pub(crate) fn effective(&self, id: Id) -> u64 {
        if let Some(value) = self.values[id as usize] {
            return value;
        }
        match id {
            Id::FillsWaiters => {
                let conns = self.u32(Id::ServeConnections);
                u64::from(conns.saturating_mul(self.u32(Id::ServeWindow)))
            }
            Id::FillsAttempts => u64::from(u32::MAX),
            Id::StoreLogMost => 16 * self.effective(Id::StoreBlock),
            Id::OriginsConnections => self.effective(Id::OriginsRequests),
            Id::StoreHeadersMax => u64::from(HEADERS_DEFAULT),
            Id::ServeConnections
            | Id::ServeWindow
            | Id::ServeStreamChunks
            | Id::ServeHeadTimeout
            | Id::ServeAnswerTimeout
            | Id::ServeTick
            | Id::ServeTls
            | Id::TlsBuffer
            | Id::StoreMemoryChunks
            | Id::StorePaths
            | Id::StoreKeyMax
            | Id::StoreBlock
            | Id::StoreDiskChunks
            | Id::StoreDrives
            | Id::StoreDiskReads
            | Id::StoreDiskWrites
            | Id::StoreLog
            | Id::StoreLogScan
            | Id::StoreSave
            | Id::StoreSeed
            | Id::FillsInFlight
            | Id::FillsRoom
            | Id::FillsRaces
            | Id::FillsTimeout
            | Id::FillsSeed
            | Id::OriginsCount
            | Id::OriginsRequests
            | Id::UploadsCount
            | Id::UploadsParts
            | Id::UploadsTimeout
            | Id::KeysCount
            | Id::KeysGrants
            | Id::KeysIdMax
            | Id::KeysSecretMax
            | Id::KeysPrefixMax
            | Id::KeysFileMax
            | Id::KeysReread
            | Id::ModesRules
            | Id::ModesPrefixMax => 0,
        }
    }
}

#[cfg(test)]
#[path = "settings/defaults_tests.rs"]
mod defaults_tests;
#[cfg(test)]
#[path = "settings/describe_tests.rs"]
mod describe_tests;
#[cfg(test)]
#[path = "settings/plan_tests.rs"]
mod plan_tests;
#[cfg(test)]
#[path = "settings/read_tests.rs"]
mod read_tests;
#[cfg(test)]
#[path = "settings/refusal_tests.rs"]
mod refusal_tests;
