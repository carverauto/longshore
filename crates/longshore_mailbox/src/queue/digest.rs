// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of a queue goes into a model checker's digest. Only with `sim`.

use super::{Entry, QueueReceiver, CLOSED, COUNT_MASK, STOPPED};
use crate::sync::Ordering;
use core::hash::{Hash, Hasher};

impl<M: Copy + Hash> QueueReceiver<M> {
    /// The queue as one thread finds it between calls: the flags, the
    /// entries waiting in order, and the receiver's own flags. Where they
    /// lie in the ring, and the counters behind that, only record how many
    /// entries ever passed, and are left out.
    pub(crate) fn digest<H: Hasher>(&self, h: &mut H) {
        let s = &*self.shared;
        let state = s.state.load(Ordering::Acquire);
        (
            state & CLOSED != 0,
            state & STOPPED != 0,
            state & COUNT_MASK,
        )
            .hash(h);
        s.closed.load(Ordering::Acquire).hash(h);
        s.stop_requested.load(Ordering::Acquire).hash(h);
        s.senders.load(Ordering::Acquire).hash(h);
        s.park_mode.load(Ordering::Acquire).hash(h);
        s.notify.load(Ordering::Acquire).hash(h);
        let tail = s.tail.load(Ordering::Acquire);
        let n = s.slots.len();
        (tail - self.head).hash(h);
        for pos in self.head..tail {
            let slot = &s.slots[pos % n];
            let published = slot.seq.load(Ordering::Acquire) == pos + 1;
            published.hash(h);
            if published {
                // SAFETY: a slot whose sequence is `pos + 1` holds the entry
                // written at `pos`, as `try_recv` reads it.
                match slot.val.with(|p| unsafe { (*p).assume_init() }) {
                    Entry::Msg(m) => (0u8, m).hash(h),
                    Entry::Stop => 1u8.hash(h),
                }
            }
        }
        (self.stop_pending, self.stop_seen, self.closed, self.armed).hash(h);
    }
}
