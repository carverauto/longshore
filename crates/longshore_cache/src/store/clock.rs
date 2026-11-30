// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The default policy: CLOCK. A hand sweeps the chunks; a block read since
//! the hand last passed is spared once, and one that was not is evicted.

use super::policy::{Fate, MemoryVictim, Placement};

/// What the policy keeps of one memory chunk.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Mark {
    /// The chunk holds a block.
    present: bool,
    /// The block was read since the hand last passed.
    referenced: bool,
    /// The block was read since it was fetched.
    hit: bool,
}

/// CLOCK over the memory tier. A victim that was read since it was fetched
/// moves to disk; one that never was, as the blocks of a scan read once
/// are, is dropped, so that a scan does not wear the drives.
#[derive(Clone, Debug)]
pub struct Clock {
    marks: Box<[Mark]>,
    hand: usize,
}

impl Clock {
    /// For a memory tier of `memory` chunks.
    #[must_use]
    pub fn new(memory: u32) -> Clock {
        Clock {
            marks: vec![Mark::default(); memory as usize].into_boxed_slice(),
            hand: 0,
        }
    }
}

impl Placement for Clock {
    fn on_memory_hit(&mut self, chunk: u32) {
        if let Some(mark) = self.marks.get_mut(chunk as usize) {
            (mark.referenced, mark.hit) = (true, true);
        }
    }

    fn on_memory_admit(&mut self, chunk: u32) {
        if let Some(mark) = self.marks.get_mut(chunk as usize) {
            *mark = Mark {
                present: true,
                referenced: false,
                hit: false,
            };
        }
    }

    fn on_memory_leave(&mut self, chunk: u32) {
        if let Some(mark) = self.marks.get_mut(chunk as usize) {
            *mark = Mark::default();
        }
    }

    fn memory_victims(&mut self, out: &mut [MemoryVictim]) -> usize {
        let mut named = 0;
        // Twice round at most: once to take the second chances away, once
        // to name what is left.
        for _ in 0..2 * self.marks.len() {
            if named == out.len() {
                break;
            }
            let at = self.hand;
            self.hand = (at + 1) % self.marks.len();
            let mark = &mut self.marks[at];
            if !mark.present {
                continue;
            }
            if mark.referenced {
                mark.referenced = false;
                continue;
            }
            // Named once: the hand passes it by until it leaves.
            mark.present = false;
            let fate = if mark.hit { Fate::Demote } else { Fate::Drop };
            out[named] = MemoryVictim::new(at as u32, fate);
            named += 1;
        }
        named
    }
}
