// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Fills on the rig's world: every operation of the origin's store that
//! ends is handed to them, their answers are kept in the order they are
//! given, and the books of fills and store are checked after every turn.

use super::origin::{World, BLOCK, STEPS};
use longshore_common::io::extents::Extent;
use longshore_common::io::Io;
use longshore_common::sim::{Faults, SimIo};
use longshore_s3_cache::fill::{FillError, FillSizes, Fills, Outcome, Parts, Waiter};
use longshore_s3_cache::store::{Clock, Path, StoreSizes, Version};

pub const WHOLE: usize = BLOCK as usize;

pub struct Drive {
    pub w: World,
    pub fills: Fills,
    /// Answers taken and not yet looked at, in the order they came.
    pub answers: Vec<(u64, Outcome)>,
}

/// The parts of `w` a fetch works on.
pub fn parts(w: &mut World) -> Parts<'_, SimIo, Clock> {
    Parts::new(&mut w.io, &mut w.x, &mut w.store, &mut w.origins)
}

impl Drive {
    /// Fills of `sizes` beside a store of `chunks` memory chunks.
    pub fn new(chunks: u32, sizes: FillSizes) -> Drive {
        Drive::on(World::new(1, Faults::default(), chunks), sizes)
    }

    /// Fills of `sizes` beside a store of `store`.
    pub fn with_store(store: StoreSizes, sizes: FillSizes) -> Drive {
        Drive::on(World::with_sizes(1, Faults::default(), store), sizes)
    }

    pub fn on(w: World, sizes: FillSizes) -> Drive {
        Drive {
            w,
            fills: Fills::new(sizes),
            answers: Vec::new(),
        }
    }

    /// Whether the books of fills and store agree.
    pub fn audit(&self) {
        let held: Vec<Extent> = self.fills.held().collect();
        self.fills.audit(&self.w.x).expect("the fills' books");
        self.w
            .store
            .audit(&self.w.x, &held)
            .expect("the store's books");
    }

    /// The version the store knows the object at `key` as.
    pub fn version(&self, key: &str) -> Option<Version> {
        let known = self.w.store.known(Path::new(0, key.as_bytes()));
        known.map(|known| known.version())
    }

    /// Request `tag` needs block `block` of the object at `key`, as the
    /// store knows it.
    pub fn want(&mut self, key: &str, block: u32, tag: u64) -> Result<Waiter, FillError> {
        let version = self.version(key).expect("a path the store knows");
        self.want_at(key, (version, block), tag)
    }

    /// Request `tag` needs block `block` of `version` of the object at
    /// `key`.
    pub fn want_at(
        &mut self,
        key: &str,
        of: (Version, u32),
        tag: u64,
    ) -> Result<Waiter, FillError> {
        let path = Path::new(0, key.as_bytes());
        let wanted = self.fills.want(&mut parts(&mut self.w), path, of, tag);
        self.audit();
        wanted
    }

    /// Request `tag` needs to know which object is at `key`.
    pub fn sight(&mut self, key: &str, tag: u64) -> Result<Waiter, FillError> {
        let path = Path::new(0, key.as_bytes());
        let seen = self.fills.sight(&mut parts(&mut self.w), path, tag);
        self.audit();
        seen
    }

    /// Hand every operation that has ended to the fills, let them start
    /// what waits and race what is slow, and take every answer they have.
    pub fn collect(&mut self) {
        while let Some(done) = self.w.poll() {
            let mine = self.fills.on_done(&mut parts(&mut self.w), done);
            assert!(mine, "an operation that was no fetch: {done:?}");
            self.audit();
        }
        self.fills.poll(&mut parts(&mut self.w));
        self.audit();
        while let Some(answer) = self.fills.next_answer() {
            self.answers.push(answer);
            self.audit();
        }
    }

    /// One tick of the backend, and what it ended.
    pub fn turn(&mut self) {
        self.w.step();
        self.collect();
    }

    /// Turn until the fills are at rest, and give the answers that came,
    /// in the order they came.
    pub fn settle(&mut self) -> Vec<(u64, Outcome)> {
        self.collect();
        for _ in 0..STEPS {
            if self.fills.at_rest() {
                return core::mem::take(&mut self.answers);
            }
            self.turn();
        }
        panic!("the fills did not come to rest in {STEPS} turns");
    }

    /// Learn which object is at `key`: its version, as the store numbers
    /// it.
    pub fn learn(&mut self, key: &str) -> Version {
        let _: Waiter = self.sight(key, u64::MAX).expect("a sight");
        assert_eq!(self.settle(), [(u64::MAX, Outcome::Filled)]);
        self.version(key).expect("a path that was learned")
    }

    /// The first `len` bytes of block `block` of `version`, if memory
    /// holds it.
    pub fn cached(&mut self, version: Version, block: u32, len: usize) -> Option<Vec<u8>> {
        let chunk = self.w.store.find(&mut self.w.x, version, block)?;
        let bytes = self.w.io.buf(chunk.buf())[..len].to_vec();
        let _: bool = self.w.store.release(&mut self.w.x, chunk);
        Some(bytes)
    }

    /// Chunks of the store nobody holds.
    pub fn free_chunks(&self) -> usize {
        self.w.x.free_count()
    }
}
