// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! One core's thread: pinned, it builds its shard and drives it until it
//! is told to stop, or its backend fails. A stop closes the shard's
//! listeners and connections as `Cache::stop` does; then, if the settings
//! say so and the disk tier is ready, the memory tier is saved, the save
//! told to end at the stop's bound. A shard whose backend fails ends on
//! its own: the node's other shards are not touched.

use crate::build::{build, Backend, Built, Shared, TIMER_TOKEN, WAKE_TOKEN};
use longshore_common::io::{Completions, Op, Token};
use longshore_s3_cache::store::StoreEvent;
use longshore_s3_cache::{Cache, Event, Stopper};
use std::sync::mpsc::Sender;

/// How a shard ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ended {
    /// It was told to stop, and did.
    Stopped {
        /// The blocks of the memory tier saved, if it was saved.
        saved: Option<u32>,
        /// Whether it stopped within `cached.stop_timeout`.
        in_time: bool,
        /// What it counted.
        counts: Box<longshore_s3_cache::Counts>,
    },
    /// It could not be built, its backend failed, or it panicked.
    Failed(String),
}

/// How often the thread looks at its stopper and its bound when nothing
/// else wakes it.
const TICK_NS: u64 = 100_000_000;
/// How long past its bound a stop may take to end what it has in flight.
const GRACE_NS: u64 = 2_000_000_000;

/// Where a shard's stop is.
#[derive(Default)]
struct Stopping {
    /// When it must be over, once asked.
    until: Option<u64>,
    /// The disk tier is ready to save to.
    disk: bool,
    /// The cache has stopped serving.
    stopped: bool,
    /// The save has begun, has been told to end, and has ended.
    saving: bool,
    told_end: bool,
    saved: Option<u32>,
}

impl Stopping {
    /// Take the cache's events.
    fn heard(&mut self, cache: &mut Cache) {
        while let Some(event) = cache.next_event() {
            match event {
                Event::Stopped => self.stopped = true,
                Event::Store(StoreEvent::DiskReady) => self.disk = true,
                Event::Store(StoreEvent::Saved { blocks }) => self.saved = Some(blocks),
                Event::Store(StoreEvent::DiskOff { .. } | StoreEvent::DiskReadOnly { .. }) => {
                    self.disk = false;
                }
                // A read's end is the cache's own; nothing else is told.
                Event::Store(_) | _ => {}
            }
        }
    }

    /// Go on with the stop at `now`: how it ended, once it has.
    fn step<B: Backend>(
        &mut self,
        io: &mut B,
        cache: &mut Cache,
        save: bool,
        now: u64,
    ) -> Option<Ended> {
        let until = self.until?;
        if self.stopped && save && self.disk && !self.saving {
            let (store, x) = cache.store_mut();
            self.saving = store.save(io, x).is_ok();
        }
        if self.saving && self.saved.is_none() && now >= until && !self.told_end {
            cache.store_mut().0.end_save();
            self.told_end = true;
        }
        let over = self.stopped && (!self.saving || self.saved.is_some());
        (over || now >= until + GRACE_NS).then_some(Ended::Stopped {
            saved: self.saved,
            in_time: over && now <= until,
            counts: Box::new(cache.counts()),
        })
    }
}

/// Run core `core`'s shard: its stopper sent on `ready` once it listens,
/// or why it could not be built.
pub fn run<B: Backend>(
    core: u16,
    shared: &Shared,
    ready: &Sender<Result<Stopper, String>>,
) -> Ended {
    pin(shared.program.pin, core);
    let built = build::<B>(core, shared);
    // The node may have given up waiting: the shard runs or ends anyway.
    drop(
        ready.send(
            built
                .as_ref()
                .map(|b| b.stopper.clone())
                .map_err(Clone::clone),
        ),
    );
    let Built {
        mut io,
        mut cache,
        stopper,
        disk,
        ..
    } = match built {
        Ok(built) => built,
        Err(why) => return Ended::Failed(why),
    };
    // A stop wakes the thread; the timer bounds how long it may not.
    let woken = io.waker().is_some() && io.submit(Token::new(WAKE_TOKEN), Op::AwaitWake).is_ok();
    let tick = Op::Timeout { nanos: TICK_NS };
    if io.submit(Token::new(TIMER_TOKEN), tick).is_err() {
        return Ended::Failed(format!("core {core}: no room for its timer"));
    }
    let save = shared.settings.value("store.save").unwrap_or(0) != 0;
    let mut out = Completions::new(256);
    let mut stop = Stopping {
        disk,
        ..Stopping::default()
    };
    loop {
        if io.tick(true, &mut out).is_err() {
            return Ended::Failed(format!("core {core}: its backend failed"));
        }
        while let Some(c) = out.pop() {
            let (token, op) = match c.token().get() {
                WAKE_TOKEN if woken => (WAKE_TOKEN, Op::AwaitWake),
                TIMER_TOKEN => (TIMER_TOKEN, tick),
                _ => {
                    let _: bool = cache.on_completion(&mut io, c);
                    continue;
                }
            };
            if io.submit(Token::new(token), op).is_err() {
                return Ended::Failed(format!("core {core}: no room for its timer"));
            }
        }
        let now = io.now_ns();
        cache.poll(&mut io, now);
        stop.heard(&mut cache);
        if stopper.asked() && stop.until.is_none() {
            stop.until = Some(now + shared.program.stop_ns);
        }
        if let Some(ended) = stop.step(&mut io, &mut cache, save, now) {
            tell(core, &cache);
            return ended;
        }
    }
}

/// What core `core`'s shard did, told as it stops.
fn tell(core: u16, cache: &Cache) {
    let (c, s) = (cache.counts(), cache.store().counts());
    eprintln!(
        "longshore-cached: core {core}: {} requests, {} reads, {} from memory, {} from disk, \
         {} fetched, {} relayed to the origin, {} to other shards ({} failed); \
         {} blocks restored, {} saved",
        c.requests(),
        c.reads(),
        c.memory_hits(),
        c.disk_hits(),
        c.misses(),
        c.relayed(),
        c.hopped(),
        c.hops_failed(),
        s.restored(),
        s.saved(),
    );
}

#[cfg(target_os = "linux")]
extern "C" {
    fn sched_setaffinity(pid: i32, len: usize, mask: *const u64) -> i32;
}

/// Pin this thread to CPU `first + core`, if the node pins.
fn pin(first: Option<usize>, core: u16) {
    #[cfg(target_os = "linux")]
    if let Some(first) = first {
        let cpu = first + usize::from(core);
        let mut mask = [0u64; 16];
        if cpu < 1024 {
            mask[cpu / 64] |= 1 << (cpu % 64);
            // SAFETY: the mask is 128 bytes, as the length says.
            let _: i32 = unsafe { sched_setaffinity(0, 128, mask.as_ptr()) };
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _: (Option<usize>, u16) = (first, core);
}
