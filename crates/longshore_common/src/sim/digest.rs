// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A digest of a state: 128 bits that are equal for two states that will
//! behave alike, whatever order of events reached them.
//!
//! A model checker merges states by their digest, so a digest takes
//! everything that can change what happens next and nothing that only
//! records how the state was reached: the simulator's digest leaves out its
//! trace hash, the address its buffers happen to sit at, and counters that
//! nothing reads back. A field left out by mistake merges states that
//! differ; the model checker's merge audit is there to catch that.

use crate::io::engine::Engine;
use crate::sim::SimIo;
use core::hash::{Hash, Hasher};
use std::sync::atomic::Ordering;

/// The prime of the trace's fold.
const PRIME: u64 = 0x0000_0100_0000_01b3;
/// Where the first lane starts: the trace's start.
const START_A: u64 = 0xcbf2_9ce4_8422_2325;
/// Where the second lane starts: any other number.
const START_B: u64 = 0x6a09_e667_f3bc_c908;

/// Folds what it is given into 128 bits, in two lanes: one is the trace's
/// fold over 64-bit words, the other the same fold over each word first
/// mixed by the splitmix64 finalizer. It is a [`Hasher`], so anything that
/// is [`Hash`] can be added with [`add`](Self::add).
#[derive(Clone, Copy, Debug)]
pub struct Digester {
    a: u64,
    b: u64,
}

impl Default for Digester {
    fn default() -> Self {
        Self::new()
    }
}

impl Digester {
    /// A digester that has been given nothing.
    pub const fn new() -> Self {
        Self {
            a: START_A,
            b: START_B,
        }
    }

    /// Add `value`.
    pub fn add<T: Hash + ?Sized>(&mut self, value: &T) {
        value.hash(self);
    }

    /// The 128 bits of everything added so far.
    pub fn digest(&self) -> u128 {
        (u128::from(self.a) << 64) | u128::from(self.b)
    }

    fn word(&mut self, w: u64) {
        self.a = (self.a ^ w).wrapping_mul(PRIME);
        self.b = (self.b ^ mix(w)).wrapping_mul(PRIME);
    }
}

/// The splitmix64 finalizer.
const fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

impl Hasher for Digester {
    fn finish(&self) -> u64 {
        self.a ^ self.b
    }

    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for w in words {
            self.word(u64::from_le_bytes(*w));
        }
        if !rest.is_empty() {
            let mut le = [0u8; 8];
            le[..rest.len()].copy_from_slice(rest);
            self.word(u64::from_le_bytes(le));
        }
        // The length, so that [1] and [1, 0] differ.
        self.word(bytes.len() as u64);
    }

    fn write_u8(&mut self, i: u8) {
        self.word(u64::from(i));
    }

    fn write_u16(&mut self, i: u16) {
        self.word(u64::from(i));
    }

    fn write_u32(&mut self, i: u32) {
        self.word(u64::from(i));
    }

    fn write_u64(&mut self, i: u64) {
        self.word(i);
    }

    fn write_usize(&mut self, i: usize) {
        self.word(i as u64);
    }
}

/// A state that can be digested. See the [module](self).
pub trait Digest {
    /// Add everything in this state that can change what it does next.
    fn digest(&self, d: &mut Digester);
}

/// The 128-bit digest of `state` alone.
pub fn digest_of<T: Digest + ?Sized>(state: &T) -> u128 {
    let mut d = Digester::new();
    state.digest(&mut d);
    d.digest()
}

impl Digest for SimIo {
    fn digest(&self, d: &mut Digester) {
        // Every field is named, so that a new one cannot be left out
        // without a decision.
        let Engine {
            // Fixed when the simulator is built.
            limits: _,
            world,
            bufs,
            // Where the pool happens to sit in memory.
            pool_base: _,
            pending,
            ready,
            files,
            next_op_id,
            next_chain_id,
            step_seq,
            // Records how the state was reached.
            trace: _,
            woken,
        } = self;
        d.add(world);
        d.add(&bufs[..]);
        d.add(&pending[..]);
        d.add(ready);
        d.add(files);
        d.add(next_op_id);
        d.add(next_chain_id);
        d.add(step_seq);
        d.add(&woken.load(Ordering::Acquire));
    }
}
