// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The default policy: CLOCK, a tier. A hand sweeps the chunks; a block
//! read since the hand last passed is spared once, and one that was not is
//! evicted.

use super::policy::{Fate, MemoryVictim, Placement};

/// What the policy keeps of one chunk.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub(super) struct Mark {
    /// The chunk holds a block.
    present: bool,
    /// The block was read since the hand last passed.
    referenced: bool,
    /// The block was read since it came into the chunk.
    hit: bool,
}

/// The marks of one tier's chunks, and the hand that sweeps them.
#[derive(Clone, Debug)]
pub(super) struct Hand {
    pub(super) marks: Box<[Mark]>,
    pub(super) at: usize,
}

impl Hand {
    fn new(chunks: u32) -> Hand {
        Hand {
            marks: vec![Mark::default(); chunks as usize].into_boxed_slice(),
            at: 0,
        }
    }

    /// The block in `chunk` was read. Whether it had been read before
    /// since it came.
    fn hit(&mut self, chunk: u32) -> bool {
        let Some(mark) = self.marks.get_mut(chunk as usize) else {
            return false;
        };
        let before = mark.hit;
        (mark.referenced, mark.hit) = (true, true);
        before
    }

    fn admit(&mut self, chunk: u32) {
        if let Some(mark) = self.marks.get_mut(chunk as usize) {
            *mark = Mark {
                present: true,
                referenced: false,
                hit: false,
            };
        }
    }

    fn leave(&mut self, chunk: u32) {
        if let Some(mark) = self.marks.get_mut(chunk as usize) {
            *mark = Mark::default();
        }
    }

    /// Name up to `most` victims, each with whether its block was read
    /// since it came; how many were named.
    fn sweep(&mut self, most: usize, mut name: impl FnMut(usize, u32, bool)) -> usize {
        let mut named = 0;
        // Twice round at most: once to take the second chances away, once
        // to name what is left.
        for _ in 0..2 * self.marks.len() {
            if named == most {
                break;
            }
            let at = self.at;
            self.at = (at + 1) % self.marks.len();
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
            name(named, at as u32, mark.hit);
            named += 1;
        }
        named
    }
}

/// CLOCK over each tier. A victim of the memory tier goes to disk if it
/// was read since it was fetched and is dropped if it was not, so that a
/// scan read once wears no drive. A block on disk moves to memory the
/// second time it is read there.
#[derive(Clone, Debug)]
pub struct Clock {
    pub(super) memory: Hand,
    pub(super) disk: Hand,
}

impl Clock {
    /// For a memory tier of `memory` chunks and no disk tier.
    #[must_use]
    pub fn new(memory: u32) -> Clock {
        Clock::with_disk(memory, 0)
    }

    /// For a memory tier of `memory` chunks and a disk tier of `disk`.
    #[must_use]
    pub fn with_disk(memory: u32, disk: u32) -> Clock {
        Clock {
            memory: Hand::new(memory),
            disk: Hand::new(disk),
        }
    }
}

impl Placement for Clock {
    fn on_memory_hit(&mut self, chunk: u32) {
        let _: bool = self.memory.hit(chunk);
    }

    fn on_memory_admit(&mut self, chunk: u32) {
        self.memory.admit(chunk);
    }

    fn on_memory_leave(&mut self, chunk: u32) {
        self.memory.leave(chunk);
    }

    fn memory_victims(&mut self, out: &mut [MemoryVictim]) -> usize {
        self.memory.sweep(out.len(), |k, chunk, hit| {
            let fate = if hit { Fate::Demote } else { Fate::Drop };
            out[k] = MemoryVictim::new(chunk, fate);
        })
    }

    fn on_disk_hit(&mut self, chunk: u32) -> bool {
        self.disk.hit(chunk)
    }

    fn on_disk_admit(&mut self, chunk: u32) {
        self.disk.admit(chunk);
    }

    fn on_disk_leave(&mut self, chunk: u32) {
        self.disk.leave(chunk);
    }

    fn disk_victims(&mut self, out: &mut [u32]) -> usize {
        self.disk.sweep(out.len(), |k, chunk, _| out[k] = chunk)
    }
}
