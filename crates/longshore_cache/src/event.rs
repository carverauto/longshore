// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a cache reports to the program that drives it.

use crate::store::StoreEvent;

/// What [`crate::Cache::next_event`] reports.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[non_exhaustive]
pub enum Event {
    /// The cache was asked to stop, and has: its listener is closed, every
    /// answer that was being sent has been sent or its connection lost,
    /// every connection is closed, and no fetch from an origin is in
    /// flight. Reported once.
    Stopped,
    /// What the store's disk tier reported: that it is ready, off or
    /// read-only, or that a planned stop of it has ended. Its reads are
    /// the cache's own business, and are not reported.
    Store(StoreEvent),
}

/// Events of the store kept for the program: a few, in the order they
/// came. The store reports a handful in its life.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Events {
    queue: [Option<Event>; EVENTS],
    /// The first, and how many there are.
    at: usize,
    len: usize,
}

/// Events kept at most: one more drops the oldest.
const EVENTS: usize = 8;

impl Events {
    pub(crate) const NONE: Events = Events {
        queue: [None; EVENTS],
        at: 0,
        len: 0,
    };

    /// Keep `event`. Whether one was dropped for it.
    pub(crate) fn push(&mut self, event: Event) -> bool {
        let full = self.len == EVENTS;
        if full {
            let _: Option<Event> = self.pop();
        }
        self.queue[(self.at + self.len) % EVENTS] = Some(event);
        self.len += 1;
        full
    }

    /// The events kept, the oldest first.
    #[cfg(feature = "sim")]
    pub(crate) fn iter(&self) -> impl Iterator<Item = Event> + '_ {
        (0..self.len).filter_map(|k| self.queue[(self.at + k) % EVENTS])
    }

    /// The oldest event kept.
    pub(crate) fn pop(&mut self) -> Option<Event> {
        if self.len == 0 {
            return None;
        }
        let event = self.queue[self.at].take();
        (self.at, self.len) = ((self.at + 1) % EVENTS, self.len - 1);
        event
    }
}
