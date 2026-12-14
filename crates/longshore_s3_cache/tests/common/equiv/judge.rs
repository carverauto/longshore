// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A request that ended, judged; and the end of a run, where nothing may
//! be left.

use super::history::Held;
use super::ops::{Pending, What};
use super::oracle::{self, Judged};
use super::script::Shape;
use super::world::World;
use super::KEYS;
use longshore_s3_cache::store::Path;

impl World {
    /// The read `p`, asking `shape`, was answered with `got`.
    pub(super) fn read_ended(
        &mut self,
        p: &Pending,
        shape: Shape,
        got: &[u8],
    ) -> Result<(), String> {
        let end = self.now();
        let (step, ns) = p.bound;
        let all = self.history.versions(p.key);
        let allowed: Vec<&Held> = all
            .iter()
            .filter(|h| h.from.step <= end.step && h.held_since(step) && h.held_since_ns(ns))
            .collect();
        let answer = oracle::parse(got);
        // A read the cache relays, of a key under no mode or of one whose
        // fetch the origin refused, is answered as the origin answered
        // it: with less than the range asked, once it was told to.
        let passed = self.books.scripted > 0;
        let (judged, of) = oracle::judge((shape, passed), answer.as_ref(), &allowed, all)?;
        let t = &mut self.tally;
        t.reads += 1;
        // A version the origin had replaced before the read began: what
        // the mode allows beyond what the origin held then.
        t.stale += u32::from(of.is_some_and(|h| h.to.is_some_and(|to| to.step < p.start.step)));
        match judged {
            Judged::Served => t.served += 1,
            Judged::Absent => t.absent += 1,
            Judged::Cut => t.cut += 1,
            Judged::Error(_) => t.errors += 1,
            Judged::Lost => t.lost += 1,
        }
        if !self.clean || matches!(judged, Judged::Served | Judged::Absent) {
            return Ok(());
        }
        // Without faults the cache answers whole, unless the object
        // changed under the read, was written around the cache, or a
        // notice of it came while it was answered.
        let changed = self.history.changed_within(p.key, p.start, end);
        let around = self.books.around[p.key].is_some_and(|at| at <= end.step);
        let noticed = self.books.noticing[p.key]
            .is_some_and(|(from, to)| from <= end.step && to >= p.start.step);
        if changed || around || noticed {
            self.tally.excused += 1;
            return Ok(());
        }
        Err(format!(
            "{judged:?} without a fault, of an object that did not change: {:?}",
            String::from_utf8_lossy(&got[..got.len().min(300)])
        ))
    }

    /// The write `p` was answered with `got`.
    pub(super) fn write_ended(&mut self, p: &Pending, got: &[u8]) -> Result<(), String> {
        let end = self.now();
        let k = p.key;
        let status = oracle::parse(got).map(|a| a.status);
        self.tally.writes += 1;
        if matches!(p.what, What::Notice) {
            if let Some(span) = &mut self.books.noticing[k] {
                span.1 = span.1.min(end.step);
            }
        }
        let landed = |body: Option<&[u8]>| {
            let at = self.history.appeared(k, body, p.start.step, end.step);
            at.unwrap_or(p.start.step)
        };
        let bound = match (&p.what, status) {
            (What::Put(body), Some(200)) => {
                let at = self.history.appeared(k, Some(body), p.start.step, end.step);
                Some(at.ok_or("a PUT answered 200 whose bytes the origin never held")?)
            }
            (What::Delete, Some(204)) => Some(landed(None)),
            (What::Notice, Some(204)) => {
                self.books.noticed[k] = self.books.noticed[k].max(p.start.step);
                None
            }
            (What::Erase, Some(204)) => None,
            (_, Some(500..=599) | None) if !self.clean => {
                self.tally.errors += 1;
                None
            }
            (_, status) => return Err(format!("a write answered {status:?}")),
        };
        if let Some(at) = bound {
            let b = &mut self.books;
            (b.wrote[k], b.wrote_since[k]) = (b.wrote[k].max(at), b.wrote_since[k].max(at));
        }
        Ok(())
    }

    /// Every request answered; then the cache given time to end what it
    /// owes: nothing open, nothing waiting, and every chunk free once the
    /// store forgets its paths.
    pub fn wind_down(&mut self) -> Result<(), String> {
        self.settle()?;
        for _ in 0..20_000 {
            let fills = self.cache.fills();
            if self.cache.open() == 0 && self.cache.at_rest() && fills.at_rest() {
                break;
            }
            self.step()?;
        }
        if self.cache.open() != 0 {
            return Err(format!("{} connections left open", self.cache.open()));
        }
        if !self.cache.at_rest() || !self.cache.fills().at_rest() {
            return Err("something left waiting".into());
        }
        let memory = self.cache.store().config().memory() as usize;
        let (store, x) = self.cache.store_mut();
        for key in KEYS {
            let _: bool = store.forget(x, Path::new(0, key.as_bytes()));
        }
        let free = self.cache.extents().free_count();
        if free != memory {
            return Err(format!("{} of {memory} chunks still held", memory - free));
        }
        Ok(())
    }
}
