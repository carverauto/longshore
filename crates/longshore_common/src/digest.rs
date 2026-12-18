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
//!
//! Two traits go into a digest. A plain value (an id, an error, an
//! outcome) derives `Hash` and is added whole with [`Digester::add`]. A
//! state that leaves something out (the simulator, a store's slots, a
//! stream, a set of connections) implements [`Digest`] instead, so that
//! its partial view is never mistaken for an ordinary hash: two of them
//! may digest alike and still differ.
//!
//! The digests are for tests and model checkers. They are compiled in
//! every build but are not covered by the crate's stability promise: the
//! value of a digest can change with any release.

use core::hash::{Hash, Hasher};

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

    /// Add `bytes`, the contents of a buffer, as `sparse` adds a pool's:
    /// in pieces, each digest kept beside a copy of its bytes and used again
    /// while they are the same. For bytes that are mostly the same from one
    /// quiet point to the next, such as the chunks a cache serves from.
    pub fn add_contents(&mut self, bytes: &[u8]) {
        self.sparse(bytes, 0, bytes.len());
    }

    /// The 128 bits of everything added so far.
    pub fn digest(&self) -> u128 {
        (u128::from(self.a) << 64) | u128::from(self.b)
    }

    fn word(&mut self, w: u64) {
        self.a = (self.a ^ w).wrapping_mul(PRIME);
        self.b = (self.b ^ mix(w)).wrapping_mul(PRIME);
    }

    /// `bytes[from..to]` as its nonzero words, each with its offset, then
    /// an end that no offset can be: as [`add_contents`](Self::add_contents)
    /// for part of a buffer, with offsets counted from the start of `bytes`.
    pub fn sparse(&mut self, bytes: &[u8], from: usize, to: usize) {
        // In pieces of `PIECE` bytes, each as its offset and its own digest,
        // a piece of zeros as its offset alone. A piece's digest is kept
        // beside a copy of the bytes it was taken of, and used again while
        // the bytes are the same: most of a pool does not change from one
        // quiet point to the next, and comparing is several times cheaper
        // than hashing. Nothing has to say a piece changed, so nothing can
        // forget to.
        let mut at = from;
        while at < to {
            let end = (at + PIECE).min(to);
            let piece = &bytes[at..end];
            if *piece == ZEROS[..piece.len()] {
                self.word(at as u64);
            } else {
                self.word(at as u64);
                let kept = piece_digest(piece);
                self.word(kept as u64);
                self.word((kept >> 64) as u64);
            }
            at = end;
        }
        self.word(u64::MAX);
        self.word(to as u64);
    }
}

/// The bytes `sparse` digests at a time.
const PIECE: usize = 4096;

/// A piece of zeros, to compare a piece with in one `memcmp`.
static ZEROS: [u8; PIECE] = [0; PIECE];

/// Each piece's digest, with a copy of the bytes it was taken of, by where
/// the piece is and how long it is.
type Pieces = std::collections::HashMap<(usize, usize), (Box<[u8]>, u128)>;

thread_local! {
    static PIECES: core::cell::RefCell<Pieces> = core::cell::RefCell::new(Pieces::new());
}

/// The digest of `piece`: the one kept for its place while its bytes are
/// those it was taken of, or a new one.
fn piece_digest(piece: &[u8]) -> u128 {
    let key = (piece.as_ptr() as usize, piece.len());
    let kept = PIECES.with(|p| {
        p.borrow()
            .get(&key)
            .filter(|(copy, _)| **copy == *piece)
            .map(|(_, d)| *d)
    });
    if let Some(d) = kept {
        return d;
    }
    let mut f = Digester::new();
    f.write(piece);
    let d = f.digest();
    // The cache is the digest's own, not the world's: what it keeps is
    // allowed outside the guard against allocation.
    crate::io::alloc_guard::allow_alloc(|| {
        PIECES.with(|p| {
            let _: Option<(Box<[u8]>, u128)> = p.borrow_mut().insert(key, (piece.into(), d));
        });
    });
    d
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

/// Each in order, after how many there are.
impl<T: Digest> Digest for [T] {
    fn digest(&self, d: &mut Digester) {
        d.write_usize(self.len());
        for x in self {
            x.digest(d);
        }
    }
}

impl<T: Digest> Digest for Vec<T> {
    fn digest(&self, d: &mut Digester) {
        self.as_slice().digest(d);
    }
}

impl<T: Digest, const N: usize> Digest for [T; N] {
    fn digest(&self, d: &mut Digester) {
        self.as_slice().digest(d);
    }
}

impl<T: Digest + ?Sized> Digest for Box<T> {
    fn digest(&self, d: &mut Digester) {
        (**self).digest(d);
    }
}

impl<T: Digest + ?Sized> Digest for &T {
    fn digest(&self, d: &mut Digester) {
        (**self).digest(d);
    }
}

/// Whether there is one, then it.
impl<T: Digest> Digest for Option<T> {
    fn digest(&self, d: &mut Digester) {
        match self {
            None => d.write_u8(0),
            Some(x) => {
                d.write_u8(1);
                x.digest(d);
            }
        }
    }
}

/// The 128-bit digest of `state` alone.
pub fn digest_of<T: Digest + ?Sized>(state: &T) -> u128 {
    let mut d = Digester::new();
    state.digest(&mut d);
    d.digest()
}
