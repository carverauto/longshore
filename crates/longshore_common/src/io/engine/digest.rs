// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The digest of an engine ([`crate::digest`]): its world's, its pool's,
//! its pending operations' and its completions'.

use super::{Engine, Pending, World};
use crate::digest::{Digest, Digester};
use crate::io::BufId;
use std::sync::atomic::Ordering;

impl<W: World + Digest> Digest for Engine<W> {
    fn digest(&self, d: &mut Digester) {
        self.digest_except(&[], d);
    }
}

impl<W: World> Engine<W> {
    /// The bytes of buffer `b`, read only: for a digest that takes part
    /// of a buffer, the part its owner will read again.
    pub fn peek(&self, b: BufId) -> &[u8] {
        let view = pool_view(self, &self.bufs, self.pool_base);
        let (start, len) = self.limits.span(b);
        &view[start..start + len]
    }
}

impl<W: World + Digest> Engine<W> {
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
fn pool_view<'b, W>(io: &Engine<W>, bufs: &'b [u8], pool_base: usize) -> &'b [u8] {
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
fn digest_pool<W>(io: &Engine<W>, bufs: &[u8], dead: &[BufId], d: &mut Digester) {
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
