// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A queue of fixed capacity, made once: first in, first out.

pub(crate) struct Fifo<T: Copy> {
    pub(super) items: Box<[T]>,
    pub(super) head: usize,
    pub(super) len: usize,
}

impl<T: Copy> Fifo<T> {
    /// Room for `capacity` items; `fill` is what an unused place holds.
    pub(crate) fn new(capacity: usize, fill: T) -> Fifo<T> {
        Fifo {
            items: vec![fill; capacity].into_boxed_slice(),
            head: 0,
            len: 0,
        }
    }

    pub(crate) const fn len(&self) -> usize {
        self.len
    }

    /// Add `item` at the end. `false`, and nothing added, when full.
    pub(crate) fn push(&mut self, item: T) -> bool {
        if self.len == self.items.len() {
            return false;
        }
        let at = (self.head + self.len) % self.items.len();
        self.items[at] = item;
        self.len += 1;
        true
    }

    /// Take the first.
    pub(crate) fn pop(&mut self) -> Option<T> {
        let left = self.len.checked_sub(1)?;
        let item = self.items[self.head];
        self.head = (self.head + 1) % self.items.len();
        self.len = left;
        Some(item)
    }
}

#[cfg(test)]
#[path = "fifo_tests.rs"]
mod tests;
