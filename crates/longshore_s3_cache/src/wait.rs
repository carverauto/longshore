// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What requests wait for, coming: the fills' answers, and the store's
//! reads of its disk tier.
//!
//! An answer of the fills names a request by the number the cache gave
//! it: a connection and the piece it waits for, or the first sight of
//! its path. A read names the chunk it read into; every piece waiting
//! for that chunk is answered, as the store joins requests for a block
//! to the read of it in flight.

use crate::body::{SIGHT, TAG_EACH};
use crate::cache::Cache;
use crate::conn::{At, State};
use crate::consistency::CONFIRM;
use crate::event::Event;
use crate::fill::{Failure, Outcome, Parts};
use crate::read::{refusal_of, TRIES_MOST};
use crate::refusal::Refusal;
use crate::store::StoreEvent;
use longshore_common::io::extents::Extent;
use longshore_common::io::Io;

impl Cache {
    /// Let the fills start what waits and race what is slow, and hand
    /// out what that answered.
    pub(crate) fn poll_fills<IO: Io>(&mut self, io: &mut IO) {
        let mut on = Parts::new(io, &mut self.x, &mut self.store, &mut self.origins);
        self.fills.poll(&mut on);
        self.fill_answers(io);
    }

    /// Hand every answer of the fills to the request it is for.
    pub(crate) fn fill_answers<IO: Io>(&mut self, io: &mut IO) {
        while let Some((tag, outcome)) = self.fills.next_answer() {
            self.on_answer(io, tag, outcome);
        }
    }

    /// The fetch request `tag` waited for ended with `outcome`.
    fn on_answer<IO: Io>(&mut self, io: &mut IO, tag: u64, outcome: Outcome) {
        let (i, which) = ((tag / TAG_EACH) as usize, tag % TAG_EACH);
        let Some(c) = self.conns.get(i).copied() else {
            self.counts.stray += 1;
            return;
        };
        if which == SIGHT || which == CONFIRM {
            if !matches!(c.state, State::Sight(_)) {
                self.counts.stray += 1;
                return;
            }
            // The waiter is answered: nothing is left to leave.
            self.conns[i].state = State::Wait;
            return match outcome {
                // The path is known now, or confirmed, unless it was
                // forgotten since: looked up again, a few times at most,
                // and served as it is known, the origin having just said.
                Outcome::Filled if c.read.tries < TRIES_MOST => {
                    self.conns[i].read.tries += 1;
                    self.conns[i].read.asked = true;
                    self.look_up(io, i);
                }
                Outcome::Filled => self.fail(io, i, Refusal::Busy),
                // A question found another object, and the cache learned
                // it; a sight was of an object a write has replaced.
                Outcome::Failed(Failure::Changed) => {
                    self.conns[i].read.asked |= which == CONFIRM;
                    self.start_over(io, i);
                }
                // The origin's own answer, refusal and all, goes to the
                // read: it is sent on whole.
                Outcome::Failed(Failure::Origin(_)) => self.forward_read(io, i),
                Outcome::Failed(failure) => self.fail(io, i, refusal_of(failure)),
            };
        }
        let (base, w) = self.window(i);
        let j = which as usize;
        let waiting = matches!(c.state, State::Wait | State::Answer { .. } | State::Body);
        if j >= w || !waiting || !matches!(self.parts[base + j].at, At::Fetching(_)) {
            self.counts.stray += 1;
            return;
        }
        self.parts[base + j].at = At::Due;
        match outcome {
            // In the store now, unless a fill that came after took its
            // chunk: then it is fetched again.
            Outcome::Filled => {
                if self.look_part(io, (i, j), false) {
                    self.pump(io, i);
                }
            }
            Outcome::Failed(Failure::Changed) => self.start_over(io, i),
            // The store had no chunk for it when its turn came, or kept
            // none of it: the piece waits for one, and is looked for at
            // the next poll, within the answer's bound.
            Outcome::Failed(Failure::Unkept) => {}
            Outcome::Failed(Failure::Origin(_)) => self.forward_read(io, i),
            Outcome::Failed(failure) => self.fail(io, i, refusal_of(failure)),
        }
    }

    /// Take everything the store reports: its reads to the pieces that
    /// wait for them, the rest to the program.
    pub(crate) fn store_events<IO: Io>(&mut self, io: &mut IO) {
        while let Some(event) = self.store.next_event() {
            match event {
                StoreEvent::Read { chunk, ok } => self.on_read(io, chunk, ok),
                StoreEvent::DiskReady
                | StoreEvent::DiskOff { .. }
                | StoreEvent::DiskReadOnly { .. }
                | StoreEvent::Saved { .. } => {
                    if self.events.push(Event::Store(event)) {
                        self.counts.events_lost += 1;
                    }
                }
            }
        }
    }

    /// A read of a block into `chunk` ended: with the block's bytes if
    /// `ok`. Each piece that waits for it has its block in hand, or,
    /// the block gone from the cache, fetches it from the origin.
    fn on_read<IO: Io>(&mut self, io: &mut IO, chunk: Extent, ok: bool) {
        for i in 0..self.conns.len() {
            let (base, w) = self.window(i);
            let mut moved = false;
            for j in 0..w {
                if self.parts[base + j].at != At::Reading(chunk) {
                    continue;
                }
                moved = true;
                if ok {
                    self.parts[base + j].at = At::Ready(chunk);
                    self.counts.disk_hits += 1;
                    continue;
                }
                let _: bool = self.store.release(&mut self.x, chunk);
                self.parts[base + j].at = At::Due;
                if !self.look_part(io, (i, j), false) {
                    moved = false;
                    break;
                }
            }
            if moved {
                self.pump(io, i);
            }
        }
    }
}
