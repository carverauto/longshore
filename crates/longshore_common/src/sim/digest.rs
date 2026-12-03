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

use crate::io::engine::{Engine, Pending};
use crate::io::BufId;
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
    /// an end that no offset can be.
    pub(crate) fn sparse(&mut self, bytes: &[u8], from: usize, to: usize) {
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

impl Digest for SimIo {
    fn digest(&self, d: &mut Digester) {
        self.digest_except(&[], d);
    }
}

impl SimIo {
    /// The bytes of buffer `b`, read only: for a digest that takes part
    /// of a buffer, the part its owner will read again.
    pub fn peek(&self, b: BufId) -> &[u8] {
        let view = pool_view(self, &self.bufs, self.pool_base);
        let (start, len) = self.limits.span(b);
        &view[start..start + len]
    }

    /// As [`Digest::digest`], with the bytes of the `dead` buffers left
    /// out: buffers whose owners write them before anything reads them
    /// again, such as a closed connection's, so that what is left in them
    /// keeps no two states apart.
    pub fn digest_except(&self, dead: &[BufId], d: &mut Digester) {
        // Every field is named, so that a new one cannot be left out
        // without a decision.
        let Engine {
            // Fixed when the simulator is built.
            limits: _,
            world,
            bufs,
            // Where the pool's aligned view begins in the allocation, which
            // depends on the address the allocator returned: the bytes are
            // read from it, and the offset itself left out.
            pool_base,
            pending,
            ready,
            files,
            // Counters that only hand out ids and steps: what is compared
            // is the order of the ids pending and whether a step is the
            // current one, which `pending` below holds.
            next_op_id: _,
            next_chain_id: _,
            step_seq,
            // Records how the state was reached.
            trace: _,
            woken,
        } = self;
        world.digest(d);
        digest_pool(self, pool_view(self, bufs, *pool_base), dead, d);
        digest_pending(pending, *step_seq, d);
        ready.digest(d);
        d.add(files);
        d.add(&woken.load(Ordering::Acquire));
    }
}

/// The pool as buffers see it: the bytes from `pool_base` on, the block
/// of alignment slack left out. Buffer spans are offsets into this view.
fn pool_view<'b>(io: &SimIo, bufs: &'b [u8], pool_base: usize) -> &'b [u8] {
    let slack = if bufs.is_empty() {
        0
    } else {
        io.limits.block_size as usize
    };
    &bufs[pool_base..pool_base + bufs.len() - slack]
}

/// The pool, without the bytes of `dead` buffers. Most of a pool is bytes
/// nothing has written, and it is digested at every quiet point of every
/// replay, so each live run of bytes goes in as its nonzero words with
/// their offsets, then where it ends: that fixes every byte, zeros
/// included, and the zeros are only read.
fn digest_pool(io: &SimIo, bufs: &[u8], dead: &[BufId], d: &mut Digester) {
    let mut spans: Vec<(usize, usize)> = dead.iter().map(|&b| io.limits.span(b)).collect();
    spans.sort_unstable();
    let mut at = 0;
    for (start, len) in spans {
        if start >= at {
            d.sparse(bufs, at, start);
            at = start + len;
        }
    }
    d.sparse(bufs, at, bufs.len());
}

/// The pending operations, in order, with what only records history taken
/// out. The engine compares operation ids for equality and order, and a new
/// one is always the largest, so each id goes in as its rank among those
/// pending (a cancel's target as the rank of the operation it names, or as
/// gone). Chain ids are compared for equality, so each goes in as the rank
/// of its chain among the chains pending. Steps are compared with the
/// current one, so each goes in by how far from it it lies.
fn digest_pending(pending: &[Pending], step_seq: u64, d: &mut Digester) {
    let rank = |id: u64| pending.iter().filter(|q| q.id < id).count();
    let chain = |id: u64| {
        if id == 0 {
            return 0;
        }
        let mut below: Vec<u64> = pending
            .iter()
            .map(|q| q.chain_id)
            .filter(|&c| c != 0 && c < id)
            .collect();
        below.sort_unstable();
        below.dedup();
        below.len() + 1
    };
    d.add(&pending.len());
    for p in pending {
        let Pending {
            token,
            op,
            deadline,
            cancelled,
            closed_under,
            id,
            cancel_target,
            attached,
            fresh,
            chain_id,
            chain_pos,
            chain_active,
            chain_aborted,
            world_tag,
            last_delivered_step,
            unix_path,
            unix_len,
            taken,
            taken_sum,
        } = p;
        d.add(token);
        d.add(op);
        d.add(deadline);
        d.add(&(*cancelled, *closed_under, *attached, *fresh));
        d.add(&rank(*id));
        d.add(&cancel_target.map(|t| pending.iter().any(|q| q.id == t).then(|| rank(t))));
        d.add(&chain(*chain_id));
        d.add(&(*chain_pos, *chain_active, *chain_aborted));
        d.add(world_tag);
        d.add(&(*last_delivered_step == step_seq));
        d.add(&unix_path[..usize::from(*unix_len)]);
        d.add(&taken.map(|(bytes, from)| (bytes, from.saturating_sub(step_seq))));
        d.add(taken_sum);
    }
}
