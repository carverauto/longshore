// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Asking a cache to stop, from any thread.
//!
//! The one thing of a cache that a second thread reaches. Its atomics are
//! `longshore_mailbox::sync`'s, which `--cfg longshore_model` swaps for the
//! model checker's (`tests/model`).
//!
//! What is promised, and model checked: exactly one `stop` is the first;
//! a stop once seen is never lost; and the first `stop` wakes the backend
//! only after the request can be seen, so the thread it wakes finds it. A
//! thread that merely polls, with nothing ordering it after another
//! thread's `stop`, may still read no stop for a moment: the flag is
//! written and read `SeqCst`, the strongest there is, and the model
//! checker (which treats `SeqCst` as weaker than it is) does not let the
//! tests claim more than the wake guarantees.

use longshore_common::io::Wake;
use longshore_mailbox::sync::{AtomicBool, Ordering};
use std::sync::Arc;

/// What a [`Stopper`] and the caches that heed it share.
pub(crate) struct Stop {
    asked: AtomicBool,
}

/// Asks the caches given it to stop. Cloned freely and sent to any thread.
#[derive(Clone)]
pub struct Stopper {
    stop: Arc<Stop>,
    wake: Option<Arc<dyn Wake>>,
}

impl Stopper {
    /// A stopper nobody has pulled. `wake` is the waker of the backend
    /// whose thread drives the cache ([`longshore_common::io::Io::waker`]):
    /// the first [`Stopper::stop`] signals it, so that a thread waiting in
    /// `tick` with an `Op::AwaitWake` in flight comes back and polls its
    /// cache. Without one, the cache learns of the stop at its next poll.
    #[must_use]
    pub fn new(wake: Option<Arc<dyn Wake>>) -> Stopper {
        Stopper {
            stop: Arc::new(Stop {
                asked: AtomicBool::new(false),
            }),
            wake,
        }
    }

    /// Ask to stop. Never blocks. Whether this call was the first to ask;
    /// the first wakes the backend, after the request can be seen.
    pub fn stop(&self) -> bool {
        let first = !self.stop.asked.swap(true, Ordering::SeqCst);
        if first {
            if let Some(wake) = &self.wake {
                wake.wake();
            }
        }
        first
    }

    /// Whether a stop has been asked for.
    #[must_use]
    pub fn asked(&self) -> bool {
        self.stop.asked()
    }

    pub(crate) fn shared(&self) -> Arc<Stop> {
        Arc::clone(&self.stop)
    }
}

impl Stop {
    pub(crate) fn asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }
}
