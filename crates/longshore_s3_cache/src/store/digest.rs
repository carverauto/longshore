// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of a store goes into a model checker's digest: everything that
//! can change what it does next.
//!
//! Every field of every part is named, so that a new one cannot be left
//! out without a decision.

use super::blocks::Blocks;
use super::clock::{Clock, Hand};
use super::disk::{Disk, DiskChunk};
use super::fifo::Fifo;
use super::format::RECORD_HEAD;
use super::logfile::{Log, Step};
use super::paths::{PathSlot, Paths};
use super::relog::Relog;
use super::tier::Tier;
use super::{Placement, Store};
use core::hash::{Hash, Hasher};
use longshore_common::digest::{Digest, Digester};
use longshore_common::io::BufId;

impl<P: Placement> Store<P> {
    /// Every chunk of the store. A digest of the simulator leaves them
    /// all out, and takes [`Store::live_spans`] in their place: a chunk
    /// that holds no block still has the bytes of the last one it held,
    /// which the store never reads again and which would tell apart two
    /// stores that behave alike.
    ///
    /// For tests and model checkers; not covered by the crate's stability
    /// promise.
    pub fn dead_buffers(&self) -> impl Iterator<Item = BufId> + '_ {
        (0..self.owners.len() as u32).map(|at| BufId::new(self.first + at))
    }

    /// The bytes the store will read again, as buffer, start and end: the
    /// block in each chunk that holds one, the entries of a log not yet
    /// appended, and what was read of an old log and is not yet applied.
    ///
    /// For tests and model checkers; not covered by the crate's stability
    /// promise.
    pub fn live_spans(&self) -> impl Iterator<Item = (BufId, u32, u32)> + '_ {
        let block = self.cfg.block();
        let owned = self.owners.iter().enumerate();
        let blocks = owned
            .filter(|(_, owner)| owner.key != 0)
            .map(move |(at, _)| (BufId::new(self.first + at as u32), 0, block));
        let log = self.tier.iter().filter_map(|tier| tier.log.as_ref());
        blocks.chain(log.flat_map(move |log| log_spans(log, block as usize)))
    }
}

/// The bytes of a log's two chunks that will be read again.
fn log_spans(log: &Log, block: usize) -> impl Iterator<Item = (BufId, u32, u32)> {
    let head = RECORD_HEAD as u32;
    let (filling, flying) = (log.buffers[log.filling], log.buffers[1 - log.filling]);
    let reading = matches!(log.step, Step::OldHead | Step::Owner(_) | Step::Replay);
    let spans = [
        // Entries written and not yet sealed into a record.
        filling.map(|b| (b.buf(), head, head + log.fill as u32)),
        // A record being appended.
        flying.map(|b| (b.buf(), 0, log.flying as u32)),
        // Records of the old log not yet applied.
        log.buffers[0]
            .filter(|_| reading)
            .map(|b| (b.buf(), log.at as u32, log.got as u32)),
        // What a new log is told and has not appended, and its record
        // being appended.
        log.re.buffer.map(|b| {
            let at = (log.re.half * (block / 2)) as u32 + head;
            (b.buf(), at, at + log.re.fill as u32)
        }),
        log.re.buffer.map(|b| {
            let at = ((1 - log.re.half) * (block / 2)) as u32;
            (b.buf(), at, at + log.re.flying as u32)
        }),
    ];
    spans.into_iter().flatten()
}

impl<P: Placement + Digest> Digest for Store<P> {
    fn digest(&self, d: &mut Digester) {
        let Store {
            // Fixed when the store is built.
            cfg: _,
            first: _,
            paths,
            blocks,
            owners,
            in_memory,
            next_version,
            policy,
            // Where a policy names its victims: written before every use.
            victims: _,
            tier,
            // Counts for the program; the store never reads them.
            counts: _,
        } = self;
        paths.digest(d);
        blocks.digest(d);
        d.add(&owners);
        d.add(&in_memory);
        d.add(&next_version);
        policy.digest(d);
        d.add(&tier.is_some());
        if let Some(tier) = tier {
            tier.digest(d);
        }
    }
}

impl Digest for Paths {
    fn digest(&self, d: &mut Digester) {
        let Paths {
            slots,
            keys,
            key_max,
            heads,
            heads_max,
            // Where in the index a slot's number lies changes no answer
            // of the table: what it finds is in the slots.
            index: _,
            // Fixed when the table is built.
            mask: _,
            seed: _,
            free,
            free_len,
            hand,
        } = self;
        for (slot, path) in slots.iter().enumerate() {
            // Of each slot's room for a key and for an ETag, the key and
            // the ETag: what lies behind them is of a path the slot held
            // before.
            let at = slot * key_max;
            d.add(&keys[at..at + usize::from(path.key_len)]);
            d.add(path.etag());
            // And of its room for the lines that describe it, those it
            // holds, if it holds them.
            if path.heads_len != super::paths::HEADS_UNKNOWN {
                let from = slot * heads_max;
                d.add(&heads[from..from + path.heads_len as usize]);
            }
            let PathSlot {
                used,
                origin,
                key_len: _,
                etag_len: _,
                etag: _,
                version,
                size,
                confirmed_ns,
                blocks,
                in_memory,
                named,
                heads_len,
            } = path;
            d.add(&(used, origin, version, size, confirmed_ns));
            d.add(&(blocks, in_memory, named, heads_len));
        }
        d.add(&free[..*free_len]);
        d.add(&hand);
    }
}

impl Digest for Blocks {
    fn digest(&self, d: &mut Digester) {
        let Blocks {
            keys,
            places,
            // Fixed when the table is built.
            mask: _,
            most: _,
            seed: _,
            len,
        } = self;
        // The blocks and their places, whatever slots they lie in: two
        // tables that hold the same answer the same, and which slots they
        // came to depends on the order blocks came and went.
        let mut all = 0u64;
        for entry in keys.iter().zip(places.iter()).filter(|(key, _)| **key != 0) {
            let mut one = std::hash::DefaultHasher::new();
            entry.hash(&mut one);
            all = all.wrapping_add(one.finish());
        }
        d.add(&all);
        d.add(&len);
    }
}

impl<T: Copy + Hash> Digest for Fifo<T> {
    fn digest(&self, d: &mut Digester) {
        let Fifo { items, head, len } = self;
        // What waits, in its order: where in the ring it lies changes
        // nothing, and what lies outside it is what was taken before.
        d.add(&len);
        for k in 0..*len {
            d.add(&items[(head + k) % items.len()]);
        }
    }
}

impl Digest for Hand {
    fn digest(&self, d: &mut Digester) {
        let Hand { marks, at, saving } = self;
        d.add(&marks);
        d.add(&at);
        d.add(&saving);
    }
}

impl Digest for Clock {
    fn digest(&self, d: &mut Digester) {
        let Clock { memory, disk } = self;
        memory.digest(d);
        disk.digest(d);
    }
}

impl Digest for Disk {
    fn digest(&self, d: &mut Digester) {
        let Disk {
            chunks,
            free,
            free_len,
            // Fixed when the tier is built.
            drives: _,
            block: _,
            head: _,
            logging: _,
            queue,
            freeing,
            passed,
            unbased,
        } = self;
        // Whether a new log was told of a chunk means something only
        // for the chunks the cursor of its rewrite has passed.
        for (at, chunk) in chunks.iter().enumerate() {
            let based = chunk.based && (at as u32) < *passed;
            d.add(&DiskChunk { based, ..*chunk });
        }
        d.add(&(passed, unbased));
        d.add(&free[..*free_len]);
        d.add(&queue);
        d.add(&freeing);
    }
}

impl Digest for Tier {
    fn digest(&self, d: &mut Digester) {
        let Tier {
            files,
            handles,
            state,
            left,
            disk,
            jobs,
            wanted,
            writes,
            // Fixed when the tier is built.
            writes_most: _,
            reads,
            reads_most: _,
            events,
            // Where a policy names its victims: written before every use.
            victims: _,
            log,
            shape: _,
            by_rank,
            saved,
            restored,
            restore_most: _,
        } = self;
        // The saved blocks' places not yet looked at to bring back.
        d.add(&(saved, restored));
        d.add(&by_rank.get(*restored as usize..*saved as usize));
        files.digest(d);
        d.add(&handles);
        d.add(&state);
        d.add(&left);
        disk.digest(d);
        d.add(&jobs);
        wanted.digest(d);
        d.add(&writes);
        d.add(&reads);
        events.digest(d);
        d.add(&log.is_some());
        if let Some(log) = log {
            log.digest(d);
        }
    }
}

impl Digest for Log {
    fn digest(&self, d: &mut Digester) {
        let Log {
            step,
            file,
            old,
            off,
            buffers,
            filling,
            fill,
            flying,
            boot,
            run,
            owner,
            pos,
            got,
            at,
            names,
            name_len,
            marked,
            foreign,
            stop,
            owes_saving,
            rank,
            dir,
            dirs,
            dir_lens,
            out,
            seq,
            re,
        } = self;
        let Relog {
            phase,
            file: new,
            buffer,
            half,
            fill: own,
            flying: own_flying,
            off: new_off,
            tail,
            part,
            doubt,
            attempt,
            at: due,
            // Fixed when the tier is built.
            most: _,
            scan: _,
        } = re;
        d.add(&(out, seq, phase, new, buffer, own, own_flying));
        d.add(&(new_off, part, doubt, attempt, due, half, tail));
        d.add(&(marked, stop, owes_saving, rank, dir));
        d.add(&dir_lens);
        for (i, len) in dir_lens.iter().enumerate() {
            let from = i * names.len();
            d.add(&dirs[from..from + usize::from(*len)]);
        }
        d.add(&step);
        d.add(&file);
        d.add(&old);
        d.add(&off);
        d.add(&buffers);
        d.add(&filling);
        d.add(&fill);
        d.add(&flying);
        d.add(&boot);
        d.add(&run);
        d.add(&owner);
        // Where the old log is read matters while it is read.
        let reading = matches!(step, Step::OldHead | Step::Owner(_) | Step::Replay);
        d.add(&reading.then_some((pos, got, at, foreign)));
        d.add(&names[..*name_len]);
    }
}

#[cfg(test)]
#[path = "digest_tests.rs"]
mod tests;
