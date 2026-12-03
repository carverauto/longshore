// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The path table: what the store knows of each object. A table of fixed
//! capacity, made once, its keys in an arena of fixed size.

use std::hash::Hasher;

/// The longest ETag a store keeps, in bytes, quotes included. S3's are 34
/// bytes, or a few more for an object uploaded in parts.
pub const ETAG_MOST: usize = 96;

/// No slot.
const NONE: u32 = u32::MAX;

/// The length of a path's describing headers when they are not known:
/// not yet learned, or more than its room holds.
pub(crate) const HEADS_UNKNOWN: u32 = u32::MAX;

/// What the store knows of one object.
#[derive(Clone, Copy, Debug, Hash)]
pub(crate) struct PathSlot {
    pub(crate) used: bool,
    pub(crate) origin: u16,
    pub(crate) key_len: u16,
    pub(crate) etag_len: u8,
    pub(crate) etag: [u8; ETAG_MOST],
    pub(crate) version: u64,
    pub(crate) size: u64,
    pub(crate) confirmed_ns: u64,
    /// Blocks of this version cached, in any tier, and in memory.
    pub(crate) blocks: u32,
    pub(crate) in_memory: u32,
    /// The number of the last log that, as far as it is written into a
    /// buffer, says this slot is of this object: what an entry that adds
    /// a block of it goes behind. 0 for none. The log in use says it if
    /// the number is its own or a later one, that of a log written to
    /// take its place, which says nothing the one in use has not said.
    pub(crate) named: u32,
    /// The length of the lines that describe the object, in the slot's
    /// room for them; [`HEADS_UNKNOWN`] when they are not known.
    pub(crate) heads_len: u32,
}

impl PathSlot {
    const FREE: PathSlot = PathSlot {
        used: false,
        origin: 0,
        key_len: 0,
        etag_len: 0,
        etag: [0; ETAG_MOST],
        version: 0,
        size: 0,
        confirmed_ns: 0,
        blocks: 0,
        in_memory: 0,
        named: 0,
        heads_len: HEADS_UNKNOWN,
    };

    pub(crate) fn etag(&self) -> &[u8] {
        &self.etag[..self.etag_len as usize]
    }
}

/// Objects by origin and key, by open addressing with linear probing over
/// a table of slot numbers that is never more than half full.
pub(crate) struct Paths {
    pub(super) slots: Box<[PathSlot]>,
    /// The keys, slot `i`'s at `i * key_max`.
    pub(super) keys: Box<[u8]>,
    pub(super) key_max: usize,
    /// The lines that describe each object, slot `i`'s at `i * heads_max`.
    pub(super) heads: Box<[u8]>,
    pub(super) heads_max: usize,
    pub(super) index: Box<[u32]>,
    pub(super) mask: usize,
    pub(super) seed: u64,
    /// Free slots; the top `free_len` entries are a stack.
    pub(super) free: Box<[u32]>,
    pub(super) free_len: usize,
    /// Where the search for a path to give up goes on.
    pub(super) hand: usize,
}

impl Paths {
    pub(crate) fn new(paths: u32, (key_max, heads_max): (u32, u32), seed: u64) -> Paths {
        let n = paths as usize;
        let slots = (n * 2).next_power_of_two().max(8);
        Paths {
            slots: vec![PathSlot::FREE; n].into_boxed_slice(),
            keys: vec![0; n * key_max as usize].into_boxed_slice(),
            key_max: key_max as usize,
            heads: vec![0; n * heads_max as usize].into_boxed_slice(),
            heads_max: heads_max as usize,
            index: vec![NONE; slots].into_boxed_slice(),
            mask: slots - 1,
            seed,
            // Popped from the end: slot 0 first.
            free: (0..paths).rev().collect(),
            free_len: n,
            hand: 0,
        }
    }

    fn hash(&self, origin: u16, key: &[u8]) -> usize {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        h.write_u64(self.seed);
        h.write_u16(origin);
        h.write(key);
        h.finish() as usize & self.mask
    }

    pub(crate) fn key(&self, slot: u32) -> &[u8] {
        let at = slot as usize * self.key_max;
        &self.keys[at..at + self.slots[slot as usize].key_len as usize]
    }

    /// The lines that describe the object in `slot`, if they are known.
    pub(crate) fn heads(&self, slot: u32) -> Option<&[u8]> {
        let len = self.slots[slot as usize].heads_len;
        let at = slot as usize * self.heads_max;
        (len != HEADS_UNKNOWN).then(|| &self.heads[at..at + len as usize])
    }

    /// The object in `slot` is described by `lines`, in the order given;
    /// not known to be, if one is not a header or they do not fit its
    /// room. Whether they are kept.
    pub(crate) fn describe<'h, I>(&mut self, slot: u32, lines: I) -> bool
    where
        I: IntoIterator<Item = (&'h [u8], &'h [u8])>,
    {
        let at = slot as usize * self.heads_max;
        let room = &mut self.heads[at..at + self.heads_max];
        let len = crate::heads::put(room, lines);
        let len = len.and_then(|len| u32::try_from(len).ok());
        self.slots[slot as usize].heads_len = len.unwrap_or(HEADS_UNKNOWN);
        len.is_some()
    }

    fn is(&self, slot: u32, origin: u16, key: &[u8]) -> bool {
        self.slots[slot as usize].origin == origin && self.key(slot) == key
    }

    /// The place in the index of the path, or the empty one its probe ends
    /// at.
    fn probe(&self, origin: u16, key: &[u8]) -> usize {
        let mut at = self.hash(origin, key);
        // One pass at most: whatever the table holds, a probe ends.
        for _ in 0..self.mask {
            if self.index[at] == NONE || self.is(self.index[at], origin, key) {
                break;
            }
            at = (at + 1) & self.mask;
        }
        at
    }

    /// The slot of a path the table knows.
    pub(crate) fn find(&self, origin: u16, key: &[u8]) -> Option<u32> {
        Some(self.index[self.probe(origin, key)]).filter(|slot| *slot != NONE)
    }

    pub(crate) fn get(&self, slot: u32) -> &PathSlot {
        &self.slots[slot as usize]
    }

    /// The path in `slot`, if there is such a slot and it holds one.
    pub(crate) fn used(&self, slot: u32) -> Option<&PathSlot> {
        self.slots.get(slot as usize).filter(|s| s.used)
    }

    pub(crate) fn get_mut(&mut self, slot: u32) -> &mut PathSlot {
        &mut self.slots[slot as usize]
    }

    /// Paths known.
    pub(crate) fn len(&self) -> usize {
        self.slots.len() - self.free_len
    }

    /// A slot for a path the table does not know, the key copied in;
    /// `None` when every slot is used, or the key longer than a slot holds.
    pub(crate) fn insert(&mut self, origin: u16, key: &[u8]) -> Option<u32> {
        if key.len() > self.key_max {
            return None;
        }
        let top = self.free_len.checked_sub(1)?;
        let slot = self.free[top];
        self.free_len = top;
        self.write(slot, origin, key);
        Some(slot)
    }

    /// Slot `slot`, which is not used, is of the path of `origin` and
    /// `key` from here, and the index finds it.
    fn write(&mut self, slot: u32, origin: u16, key: &[u8]) {
        let at = slot as usize * self.key_max;
        self.keys[at..at + key.len()].copy_from_slice(key);
        self.slots[slot as usize] = PathSlot {
            used: true,
            origin,
            key_len: key.len() as u16,
            ..PathSlot::FREE
        };
        let place = self.probe(origin, key);
        self.index[place] = slot;
    }

    /// Forget the path in `slot`.
    pub(crate) fn remove(&mut self, slot: u32) {
        if self.unlink(slot) {
            self.free[self.free_len] = slot;
            self.free_len += 1;
        }
    }

    /// Every slot free, as when the table was made.
    pub(crate) fn clear(&mut self) {
        self.slots.fill(PathSlot::FREE);
        self.index.fill(NONE);
        self.hand = 0;
        self.restack();
    }

    /// The path of `origin` and `key` in slot `slot`, as a log that is
    /// taken back says it was. `false`, and nothing changed, if there is
    /// no such slot, it is used, the key is longer than a slot holds, or
    /// the table knows the path already. The free slots are not kept up
    /// meanwhile: [`Paths::restack`] finds them when the log is done.
    pub(crate) fn put(&mut self, slot: u32, origin: u16, key: &[u8]) -> bool {
        let free = |s: &PathSlot| !s.used;
        if !self.slots.get(slot as usize).is_some_and(free) || key.len() > self.key_max {
            return false;
        }
        if self.find(origin, key).is_some() {
            return false;
        }
        self.write(slot, origin, key);
        true
    }

    /// Take the path out of `slot`, as a log that is taken back says a
    /// later one took its place. Whether there was one.
    pub(crate) fn unput(&mut self, slot: u32) -> bool {
        self.slots.get(slot as usize).is_some_and(|s| s.used) && self.unlink(slot)
    }

    /// The free slots are those that hold no path, lowest first.
    pub(crate) fn restack(&mut self) {
        self.free_len = 0;
        for slot in (0..self.slots.len()).rev() {
            if !self.slots[slot].used {
                self.free[self.free_len] = slot as u32;
                self.free_len += 1;
            }
        }
    }

    /// Take the path in `slot` out of the index and empty the slot.
    /// Whether it was there.
    fn unlink(&mut self, slot: u32) -> bool {
        let s = self.slots[slot as usize];
        let mut hole = self.probe(s.origin, self.key(slot));
        if self.index[hole] != slot {
            return false;
        }
        self.index[hole] = NONE;
        self.slots[slot as usize] = PathSlot::FREE;
        // Close the gap, as the block table does.
        let mut at = hole;
        loop {
            at = (at + 1) & self.mask;
            let moved = self.index[at];
            if moved == NONE {
                return true;
            }
            let home = self.hash(self.slots[moved as usize].origin, self.key(moved));
            let reachable =
                (at.wrapping_sub(home) & self.mask) < (at.wrapping_sub(hole) & self.mask);
            if !reachable {
                self.index[hole] = moved;
                self.index[at] = NONE;
                hole = at;
            }
        }
    }

    /// A path with no block in memory, to give up for a new one: the next
    /// from where the last search ended.
    pub(crate) fn victim(&mut self) -> Option<u32> {
        let n = self.slots.len();
        for step in 0..n {
            let at = (self.hand + step) % n;
            if self.slots[at].used && self.slots[at].in_memory == 0 {
                self.hand = at + 1;
                return Some(at as u32);
            }
        }
        None
    }

    /// Every path known: its slot and what is known of it.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (u32, &PathSlot)> + '_ {
        let slots = self.slots.iter().enumerate();
        slots.filter(|(_, s)| s.used).map(|(i, s)| (i as u32, s))
    }
}

#[cfg(test)]
#[path = "paths_tests.rs"]
mod tests;
