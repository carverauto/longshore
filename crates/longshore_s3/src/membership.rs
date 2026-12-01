// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The shards of the cluster, shared by a node's cores.
//!
//! One thread learns the map (a cache's `Refresher`, or a client's
//! learner) and publishes it here; each core's cache, or each I/O thread
//! of a client, looks once a poll whether it changed, and takes a copy if
//! it did. Nothing on a request's path locks: a core reads the copy
//! it holds, and only a change, which is rare, is copied under the lock.
//!
//! What is promised, and model checked (`tests/model`): a core that sees
//! a version sees the map published with it, never part of one and part
//! of another; and a core that looks after a publish has finished sees
//! it. Its atomics and its lock are `longshore_mailbox::sync`'s, which
//! `--cfg longshore_model` swaps for the model checker's.

use crate::shards::Shards;
use longshore_mailbox::sync::{AtomicU64, Mutex, Ordering};
use std::sync::PoisonError;

/// The shards of the cluster as last learned. Shared, behind an `Arc`,
/// by the threads that route by it and the thread that learns it.
pub struct Membership {
    /// How many maps were published: what a core compares with the count
    /// it saw last.
    published: AtomicU64,
    map: Mutex<Shards>,
}

impl Default for Membership {
    fn default() -> Membership {
        Membership::new()
    }
}

impl Membership {
    /// No map yet: no node owns anything.
    #[must_use]
    pub fn new() -> Membership {
        Membership {
            published: AtomicU64::new(0),
            map: Mutex::new(Shards::new()),
        }
    }

    /// Publish `map`, if it is another than the one published last.
    /// Whether it was.
    pub fn publish(&self, map: &Shards) -> bool {
        let mut held = self.map.lock().unwrap_or_else(PoisonError::into_inner);
        if *held == *map {
            return false;
        }
        *held = *map;
        // Counted under the lock: a core that reads the count after the
        // lock is let go finds the map it counts.
        let _: u64 = self.published.fetch_add(1, Ordering::AcqRel);
        true
    }

    /// How many maps were published.
    #[must_use]
    pub fn published(&self) -> u64 {
        self.published.load(Ordering::Acquire)
    }

    /// The map published last, and its count, if any was published since
    /// the `seen`th: `None` if none was.
    #[must_use]
    pub fn since(&self, seen: u64) -> Option<(u64, Shards)> {
        if self.published.load(Ordering::Acquire) == seen {
            return None;
        }
        let held = self.map.lock().unwrap_or_else(PoisonError::into_inner);
        // Read under the lock: the count and the map go together.
        let count = self.published.load(Ordering::Acquire);
        Some((count, *held))
    }
}

#[cfg(test)]
#[path = "membership_tests.rs"]
mod tests;
