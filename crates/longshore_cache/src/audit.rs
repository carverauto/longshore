// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The check at rest: whether a cache's own books agree with each other.
//!
//! Called by the tests after every step, between two calls of the cache.
//! It reads nothing but the cache, changes nothing and allocates nothing.

use crate::cache::{Cache, Told};
use crate::conn::{bit, Conn, State, Want, K_RECV, K_SEND};
use crate::listen::Listening;

/// What [`Cache::audit`] found: which books disagree.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Broken {
    what: &'static str,
}

impl Broken {
    pub(crate) const fn new(what: &'static str) -> Broken {
        Broken { what }
    }

    /// Which books disagree.
    #[must_use]
    pub const fn what(&self) -> &'static str {
        self.what
    }
}

pub(crate) const ACCEPT: &str = "the accept in flight and the slot kept for it disagree";
pub(crate) const IDLE_SLOT: &str = "a slot with no connection has something in flight or waiting";
pub(crate) const HEAD_FULL: &str = "a head as long as its buffer is still being read";
pub(crate) const HEAD_OPS: &str = "a head being read has not exactly its receive";
pub(crate) const ANSWER_DONE: &str = "an answer sent whole is still being sent";
pub(crate) const ANSWER_OPS: &str = "an answer being sent has not exactly its send";
pub(crate) const CLOSING_OPS: &str = "a closing slot waits for nothing";
pub(crate) const LISTENER: &str = "the listener's close and its state disagree";
pub(crate) const STOPPED: &str = "reported stopped with something left";

impl Cache {
    /// Whether the cache's books agree: every slot has exactly the
    /// operations its state calls for, the accept in flight has its slot,
    /// and a cache that reported itself stopped holds nothing.
    pub fn audit(&self) -> Result<(), Broken> {
        match self.broken() {
            Some(what) => Err(Broken { what }),
            None => Ok(()),
        }
    }

    fn broken(&self) -> Option<&'static str> {
        let kept = |c: &&Conn| c.state == State::Accepting;
        if self.conns.iter().filter(kept).count() != usize::from(self.listener.accepting) {
            return Some(ACCEPT);
        }
        if let Some(what) = self.conns.iter().find_map(|c| slot(c, self.cfg.head_max)) {
            return Some(what);
        }
        if self.listener.want_close && self.listener.st != Listening::Closing {
            return Some(LISTENER);
        }
        let held = self.conns.iter().any(|c| c.state != State::Free);
        if self.told != Told::No && (held || !self.listener.is_shut()) {
            return Some(STOPPED);
        }
        None
    }
}

/// What is wrong with slot `c`, if anything.
fn slot(c: &Conn, head_max: u32) -> Option<&'static str> {
    // Exactly `kind` in flight, or waiting to be submitted, and nothing else.
    let only = |kind: u64, want: Want| {
        let submitted = c.flying == bit(kind) && c.want == Want::Nothing;
        let waiting = c.flying == 0 && c.want == want;
        submitted || waiting
    };
    match c.state {
        State::Free | State::Accepting => {
            (c.flying != 0 || c.want != Want::Nothing || c.ahead != 0).then_some(IDLE_SLOT)
        }
        State::Head { have } if have >= head_max => Some(HEAD_FULL),
        State::Head { .. } => (!only(K_RECV, Want::Recv)).then_some(HEAD_OPS),
        State::Answer { off, len } if off >= len => Some(ANSWER_DONE),
        State::Answer { .. } => (!only(K_SEND, Want::Send)).then_some(ANSWER_OPS),
        // Its close in flight or waiting, or what else it had still in flight.
        State::Closing => (c.flying == 0 && c.want != Want::Close).then_some(CLOSING_OPS),
    }
}

#[cfg(test)]
#[path = "audit_tests.rs"]
mod tests;
