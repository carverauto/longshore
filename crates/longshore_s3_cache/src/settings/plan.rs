// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Settings into the counts a cache, its key table and its mode table
//! are planned with.

use super::table::Id;
use super::Settings;
use crate::fill::FillSizes;
use crate::keys::KeysSizes;
use crate::modes::ModesSizes;
use crate::store::StoreSizes;
use crate::CacheSizes;
use longshore_common::io::Limits;

impl Settings {
    /// A setting's value as a `u32`; its range keeps it within one.
    pub(super) fn u32(&self, id: Id) -> u32 {
        u32::try_from(self.effective(id)).unwrap_or(u32::MAX)
    }

    pub(super) fn on(&self, id: Id) -> bool {
        self.effective(id) != 0
    }

    /// The counts to plan a cache with: give them to
    /// [`crate::CacheConfig::plan`], over [`Settings::limits`]. Every
    /// setting is given to its builder, `auto` ones excepted, which are
    /// left to the plan or worked out as it would; with no origin the
    /// origins' settings are not given.
    #[must_use]
    pub fn sizes(&self) -> CacheSizes {
        let mut sizes = CacheSizes::new(self.u32(Id::ServeConnections), self.store_sizes())
            .with_window(self.u32(Id::ServeWindow))
            .with_stream_chunks(self.u32(Id::ServeStreamChunks))
            .with_head_ns(self.effective(Id::ServeHeadTimeout))
            .with_answer_ns(self.effective(Id::ServeAnswerTimeout))
            .with_tick_ns(self.effective(Id::ServeTick))
            .with_uploads(self.u32(Id::UploadsCount), self.u32(Id::UploadsParts))
            .with_upload_ns(self.effective(Id::UploadsTimeout))
            .with_fills(self.fill_sizes());
        let origins = u16::try_from(self.effective(Id::OriginsCount)).unwrap_or(u16::MAX);
        if origins > 0 {
            let (conns, requests) = (
                self.u32(Id::OriginsConnections),
                self.u32(Id::OriginsRequests),
            );
            sizes = sizes.with_origins(origins, conns, requests);
        }
        if self.on(Id::ServeTls) {
            sizes = sizes.with_tls();
        }
        sizes
    }

    /// The counts of the cache's store, as [`Settings::sizes`] gives them.
    #[must_use]
    pub fn store_sizes(&self) -> StoreSizes {
        let mut store = StoreSizes::new(self.u32(Id::StoreMemoryChunks), self.u32(Id::StorePaths))
            .with_key_max(self.u32(Id::StoreKeyMax))
            .with_block(self.u32(Id::StoreBlock))
            .with_seed(self.effective(Id::StoreSeed));
        if self.values[Id::StoreHeadersMax as usize].is_some() {
            store = store.with_headers_max(self.u32(Id::StoreHeadersMax));
        }
        let disk = self.u32(Id::StoreDiskChunks);
        if disk > 0 {
            store = store
                .with_disk(disk, self.u32(Id::StoreDrives))
                .with_disk_ops(self.u32(Id::StoreDiskReads), self.u32(Id::StoreDiskWrites));
        }
        if self.on(Id::StoreLog) {
            store = store.with_log().with_log_scan(self.u32(Id::StoreLogScan));
            if let Some(bytes) = self.values[Id::StoreLogMost as usize] {
                store = store.with_log_most(bytes);
            }
        }
        if self.on(Id::StoreSave) {
            store = store.with_save();
        }
        store
    }

    /// The fills' counts, as [`Settings::sizes`] gives them.
    #[must_use]
    pub fn fill_sizes(&self) -> FillSizes {
        let mut fills = FillSizes::new(self.u32(Id::FillsInFlight), self.u32(Id::FillsWaiters))
            .with_room(self.u32(Id::FillsRoom))
            .with_races(self.u32(Id::FillsRaces))
            .with_within_ns(self.effective(Id::FillsTimeout))
            .with_seed(self.effective(Id::FillsSeed));
        if self.values[Id::FillsAttempts as usize].is_some() {
            fills = fills.with_attempts(self.u32(Id::FillsAttempts));
        }
        fills
    }

    /// The counts to plan the cache's key table with
    /// ([`crate::keys::KeysConfig::plan`]).
    #[must_use]
    pub fn keys_sizes(&self) -> KeysSizes {
        KeysSizes::new(self.u32(Id::KeysCount), self.u32(Id::KeysGrants))
            .with_id_max(self.u32(Id::KeysIdMax))
            .with_secret_max(self.u32(Id::KeysSecretMax))
            .with_prefix_max(self.u32(Id::KeysPrefixMax))
            .with_file_max(self.u32(Id::KeysFileMax))
            .with_reread_ns(self.effective(Id::KeysReread))
    }

    /// The size of the cache's mode table ([`crate::modes::Modes::new`]).
    #[must_use]
    pub fn modes_sizes(&self) -> ModesSizes {
        ModesSizes::new(self.u32(Id::ModesRules)).with_prefix_max(self.u32(Id::ModesPrefixMax))
    }

    /// `base` with the pool's large class taken at `tls.buffer` bytes, if
    /// the cache serves TLS and nothing has the class yet: plan the cache
    /// over the result. A class something else already has buffers of
    /// keeps its size, and TLS takes it, as [`crate::CacheSizes::with_tls`]
    /// says. Plan the cache before the key table, whose file is read
    /// into a buffer of the same class.
    #[must_use]
    pub fn limits(&self, base: Limits) -> Limits {
        if self.on(Id::ServeTls) && base.buffers() == 0 {
            base.with_buffer_size(self.u32(Id::TlsBuffer))
        } else {
            base
        }
    }
}
