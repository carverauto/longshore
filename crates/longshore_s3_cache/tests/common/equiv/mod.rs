// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The equivalence check: reads through the cache held against the
//! origin's history, with writes through the cache and around it,
//! evictions, restarts and faults, each mode held to its own promise.
//! The fuzz target `cache_equiv` and the seeded test `equiv` run this
//! harness; only where the script comes from differs.
//!
//! A cache keeps `imm/` under `immutable`, `thr/` under `through`, `ttl/`
//! under `ttl=150ms` and `val/` under `validate`, and relays `raw/`, which
//! is under no mode. Its memory tier is six chunks, so blocks are evicted
//! to a disk tier with a log, which a restart keeps. Two clients read and
//! write through it; a third deletes at the origin around it, and the
//! harness writes there directly. Every request is one connection.
//!
//! The history of each key is every version the origin held, its absence
//! included, and from when to when (`history`). A read is held to this
//! (`ops`): the answer is the whole content of the range asked of one
//! version (its bytes, its ETag, its size; a 404 of an absence; a 416 of
//! a version the range misses), or a prefix of it in a response ended as
//! failed, or an error; never of another key, never of two versions, and
//! of no version the origin took after the read ended. And the version is
//! one the key's mode allows, held at some moment at or after a bound:
//!
//! - no mode, and `validate`: the read's start;
//! - `ttl`: the read's start less the period, and less the most an
//!   attempt at the origin takes, as the cache stamps a confirmation
//!   when its answer comes;
//! - `through`: the version of the last write through the cache that was
//!   answered before the read began, the start of the last notice
//!   answered before it, and the last restart, after which a kept path
//!   is confirmed once (a write around the cache may be missed until its
//!   notice);
//! - `immutable`: the first request of the key through the cache, and
//!   the version of the last write through it answered since the last
//!   restart (a path kept from an earlier run is served as it was).
//!
//! In every mode with a cache, a write through it is a bound too, since
//! a write and the reads of its key meet at the cache in every mode.
//! An error is allowed and counted; in a run without faults it is a
//! failure unless the key changed at the origin during the read, was
//! written around the cache before it ended, or a notice of it was in
//! flight during it (which forgets the path, as a change would). Every request is answered
//! once; the cache's books agree after every completion and poll; and at
//! the end nothing is left open and every chunk is free once the store
//! forgets its paths.

mod history;
mod judge;
mod ops;
mod oracle;
mod script;
mod world;

pub use script::{Bytes, Seeded, Source, ALL};
use world::World;

use longshore_common::sim::Faults;
use longshore_s3_cache::store::BLOCK_MIN;

pub const MS: u64 = 1_000_000;
/// The store's block.
pub const BLOCK: u32 = BLOCK_MIN;
/// The keys, by the mode of their prefix.
pub const KEYS: [&str; 6] = ["imm/a", "thr/a", "thr/b", "ttl/a", "val/a", "raw/a"];
/// The cache's modes.
pub const MODES: &str = "0:imm/ immutable\n0:thr/ through\n0:ttl/ ttl=150ms\n0:val/ validate\n";
/// The period of `ttl/`.
pub const PERIOD_NS: u64 = 150 * MS;
/// The network's faults in a run that has them: held back, reordered,
/// cut, and now and then reset or refused.
pub const FAULTS: Faults = Faults::NONE
    .with_delay(100_000)
    .with_reorder(100_000)
    .with_short_send(100_000)
    .with_partial_recv(100_000)
    .with_reset(2_000)
    .with_connect_refused(5_000);

/// What the mode of a key promises.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Promise {
    Immutable,
    Through,
    Ttl,
    Validate,
    /// Under no mode: relayed.
    Relayed,
}

/// The promise of key `k` of [`KEYS`].
pub fn promise(k: usize) -> Promise {
    match KEYS[k].split('/').next() {
        Some("imm") => Promise::Immutable,
        Some("thr") => Promise::Through,
        Some("ttl") => Promise::Ttl,
        Some("val") => Promise::Validate,
        Some(_) | None => Promise::Relayed,
    }
}

/// The keys of [`KEYS`] under `promise`.
pub fn keys_of(promise_: Promise) -> Vec<usize> {
    (0..KEYS.len())
        .filter(|k| promise(*k) == promise_)
        .collect()
}

/// How a run is set up.
#[derive(Clone, Copy, Debug)]
pub struct Setup<'a> {
    pub seed: u64,
    pub faults: Faults,
    /// The origin may be scripted to misbehave.
    pub misbehave: bool,
    /// The cache may be restarted.
    pub restarts: bool,
    /// The keys the script uses, as indices of [`KEYS`].
    pub keys: &'a [usize],
}

/// What a run did.
#[derive(Clone, Copy, Default, Debug)]
pub struct Tally {
    pub reads: u32,
    /// Answered with bytes, an ETag and size, or a 416.
    pub served: u32,
    pub absent: u32,
    /// Of a version the origin had replaced before the read began.
    pub stale: u32,
    pub cut: u32,
    pub errors: u32,
    pub lost: u32,
    /// Errors in a run without faults, where the key had changed.
    pub excused: u32,
    pub writes: u32,
    pub restarts: u32,
    pub steps: u64,
    /// The backend's time the run took.
    pub ns: u64,
}

/// What the harness knows of each key besides its history: the bounds
/// the reads of it are held to.
pub struct Books {
    /// The step of the first request of each key through the cache.
    pub touched: [Option<u64>; KEYS.len()],
    /// The step from which the version of the last write through the
    /// cache answered was held; and of those since the last restart.
    pub wrote: [u64; KEYS.len()],
    pub wrote_since: [u64; KEYS.len()],
    /// The start of the last notice answered.
    pub noticed: [u64; KEYS.len()],
    /// The last notice begun, from its start to its end (`u64::MAX`
    /// while it is in flight): the cache forgets the path, and a
    /// response in flight of it may end as failed.
    pub noticing: [Option<(u64, u64)>; KEYS.len()],
    /// The first write around the cache.
    pub around: [Option<u64>; KEYS.len()],
    /// The step of the last restart.
    pub restart: u64,
    /// The disk tier is ready.
    pub ready: bool,
    /// Objects written so far, which makes each one's bytes its own.
    pub made: u64,
    /// Misbehaviours scripted at the origin.
    pub scripted: u32,
}

impl Books {
    pub fn new() -> Books {
        Books {
            touched: [None; KEYS.len()],
            wrote: [0; KEYS.len()],
            wrote_since: [0; KEYS.len()],
            noticed: [0; KEYS.len()],
            noticing: [None; KEYS.len()],
            around: [None; KEYS.len()],
            restart: 0,
            ready: false,
            made: 0,
            scripted: 0,
        }
    }
}

/// Run the script `source` as `setup` says: the tally, or what was
/// wrong.
pub fn run(setup: &Setup<'_>, source: &mut dyn Source) -> Result<Tally, String> {
    // `Faults` has no equality; its fields all show in its debug form.
    let calm = format!("{:?}", setup.faults) == format!("{:?}", Faults::NONE);
    let clean = calm && !setup.misbehave;
    let mut w = World::new(setup.seed, setup.faults, clean);
    w.stock(setup.seed)?;
    while let Some(op) = script::next(source, setup.keys) {
        w.act(op, setup)
            .map_err(|e| format!("{e}\n  at {op:?}, step {}", w.step))?;
    }
    w.wind_down()?;
    (w.tally.steps, w.tally.ns) = (w.step, w.now().ns);
    Ok(w.tally)
}
