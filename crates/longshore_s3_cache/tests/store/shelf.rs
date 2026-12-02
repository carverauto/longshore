// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A store and the hold counts of its chunks, with the books checked
//! after every call.

use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::Limits;
use longshore_s3_cache::store::{
    Clock, Path, Placement, Store, StoreConfig, StoreError, StoreSizes, Version, BLOCK_MIN,
};

/// The block of every shelf: the smallest there is.
pub const BLOCK: u32 = BLOCK_MIN;
/// The longest key a shelf keeps.
pub const KEY_MAX: u32 = 32;
/// Buffers of the block-aligned class that are someone else's, planned
/// before the store: a chunk's number is not its buffer's.
pub const AHEAD: u32 = 3;

/// The object at `key` of origin 0.
pub fn path(key: &str) -> Path<'_> {
    Path::new(0, key.as_bytes())
}

pub struct Shelf<P: Placement = Clock> {
    pub store: Store<P>,
    pub x: Extents,
    pub limits: Limits,
    /// The holds the test has: on chunks taken for a fill, or found for a read.
    pub held: Vec<Extent>,
}

pub fn sizes(memory: u32, paths: u32) -> StoreSizes {
    StoreSizes::new(memory, paths)
        .with_block(BLOCK)
        .with_key_max(KEY_MAX)
}

/// What a shelf is planned onto: [`AHEAD`] buffers of another set, and
/// small buffers a disk tier's files can keep a path in.
pub fn before() -> Limits {
    Limits::BASE
        .with_small_buffer_size(1024)
        .with_aligned_buffer_size(BLOCK)
        .with_aligned_buffers(AHEAD)
}

impl Shelf<Clock> {
    /// A store of `memory` chunks that knows up to `paths` objects.
    pub fn new(memory: u32, paths: u32) -> Shelf<Clock> {
        let (limits, config) = StoreConfig::plan(before(), sizes(memory, paths)).unwrap();
        Shelf {
            store: Store::new(config, &limits),
            x: config.extents(&limits),
            limits,
            held: Vec::new(),
        }
    }
}

impl<P: Placement> Shelf<P> {
    /// As [`Shelf::new`], with `policy`.
    pub fn with(memory: u32, paths: u32, policy: P) -> Shelf<P> {
        Shelf::of(sizes(memory, paths), policy)
    }

    /// A store of `sizes`, with `policy`.
    pub fn of(sizes: StoreSizes, policy: P) -> Shelf<P> {
        let (limits, config) = StoreConfig::plan(before(), sizes).unwrap();
        Shelf {
            store: Store::with_policy(config, &limits, policy),
            x: config.extents(&limits),
            limits,
            held: Vec::new(),
        }
    }

    pub fn audit(&self) {
        if let Err(broken) = self.store.audit(&self.x, &self.held) {
            panic!("the store's books disagree: {}", broken.what());
        }
    }

    /// The origin says `key` of origin 0 is `blocks` whole blocks at `etag`.
    pub fn learn(&mut self, key: &str, etag: &str, blocks: u64) -> Result<Version, StoreError> {
        let size = blocks * u64::from(BLOCK);
        self.learn_at(Path::new(0, key.as_bytes()), etag, size, 0)
    }

    pub fn learn_at(
        &mut self,
        path: Path<'_>,
        etag: &str,
        size: u64,
        now_ns: u64,
    ) -> Result<Version, StoreError> {
        let learned = self
            .store
            .learn(&mut self.x, path, (etag.as_bytes(), size), now_ns);
        self.audit();
        learned
    }

    pub fn forget(&mut self, key: &str) -> bool {
        let known = self.store.forget(&mut self.x, Path::new(0, key.as_bytes()));
        self.audit();
        known
    }

    /// A chunk for a fill, held by the test.
    pub fn take(&mut self) -> Option<Extent> {
        let chunk = self.store.take(&mut self.x);
        self.held.extend(chunk);
        self.audit();
        chunk
    }

    /// Keep `chunk`, which the test holds, as block `block` of `version`
    /// of `key`; the test's hold stays.
    pub fn insert(
        &mut self,
        key: &str,
        version: Version,
        block: u32,
        chunk: Extent,
    ) -> Result<(), StoreError> {
        let path = Path::new(0, key.as_bytes());
        let kept = self
            .store
            .insert(&mut self.x, path, (version, block), chunk);
        self.audit();
        kept
    }

    /// Let go of a hold of the test's.
    pub fn release(&mut self, chunk: Extent) -> bool {
        let free = self.store.release(&mut self.x, chunk);
        let at = self
            .held
            .iter()
            .position(|e| *e == chunk)
            .expect("a hold of the test's");
        let _: Extent = self.held.remove(at);
        self.audit();
        free
    }

    /// Fetch block `block` of `version` of `key`: a chunk taken, kept, and
    /// the test's hold let go. The chunk it went into, or why not.
    pub fn fill(&mut self, key: &str, version: Version, block: u32) -> Result<Extent, StoreError> {
        let chunk = self.take().ok_or(StoreError::Full)?;
        let kept = self.insert(key, version, block, chunk);
        assert!(
            !self.release(chunk) || kept.is_err(),
            "a kept chunk is not free"
        );
        kept.map(|()| chunk)
    }

    /// As [`Shelf::fill`], for a block that must be kept.
    pub fn keep(&mut self, key: &str, version: Version, block: u32) {
        if let Err(why) = self.fill(key, version, block) {
            panic!("block {block} of {key} was not kept: {why:?}");
        }
    }

    /// As [`Shelf::learn`], for a path that must be learned and whose
    /// version the test does not need.
    pub fn know(&mut self, key: &str, etag: &str, blocks: u64) {
        if let Err(why) = self.learn(key, etag, blocks) {
            panic!("{key} was not learned: {why:?}");
        }
    }

    /// Read block `block` of `version`: its chunk, held by the test.
    pub fn find(&mut self, version: Version, block: u32) -> Option<Extent> {
        let chunk = self.store.find(&mut self.x, version, block);
        self.held.extend(chunk);
        self.audit();
        chunk
    }

    /// Whether block `block` of `version` is cached: a read, let go at once.
    pub fn has(&mut self, version: Version, block: u32) -> bool {
        match self.find(version, block) {
            Some(chunk) => {
                assert!(!self.release(chunk), "the store still holds it");
                true
            }
            None => false,
        }
    }

    /// The number of `chunk` in the tier.
    pub fn number(&self, chunk: Extent) -> u32 {
        chunk.buf().get() - self.limits.aligned(AHEAD).get()
    }
}
