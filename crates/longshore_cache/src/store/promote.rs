// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Reading the disk tier: one direct read a block, into a memory chunk,
//! checked, and the block moved back to memory when the policy says so.

use super::blocks::Place;
use super::disk::{DiskChunk, Use};
use super::drive::StoreEvent;
use super::key::block_key;
use super::{Moving, Owner, Placement, Store, StoreError, Version, BLOCKS_MOST};
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::Io;
use longshore_file::FileError;

impl<P: Placement> Store<P> {
    /// Read block `block` of `version`, which is on disk, into a memory
    /// chunk held for the caller, who releases it with [`Store::release`]
    /// when done. The bytes are there, and checked, when
    /// [`StoreEvent::Read`] names the chunk with `ok`; without `ok` the
    /// block is gone from the cache, and the caller, who still holds the
    /// chunk, fetches it from the origin.
    ///
    /// A block being read already is not read twice: the chunk of the
    /// read in flight is returned, held once more, and the one event
    /// answers every caller.
    pub fn read<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        version: Version,
        block: u32,
    ) -> Result<Extent, StoreError> {
        if u64::from(block) >= BLOCKS_MOST {
            return Err(StoreError::NotOnDisk);
        }
        let Some(Place::Disk(d)) = self.blocks.get(block_key(version, block)) else {
            return Err(StoreError::NotOnDisk);
        };
        let tier = self.tier.as_ref().ok_or(StoreError::NotOnDisk)?;
        if let Some(chunk) = tier.disk.get(d).and_then(|c| c.reading) {
            return match x.hold(chunk) {
                Ok(()) => Ok(chunk),
                Err(_) => Err(StoreError::Chunk),
            };
        }
        if tier.reads == tier.reads_most {
            return Err(StoreError::Busy);
        }
        let chunk = self.take(x).ok_or(StoreError::Full)?;
        let started = self
            .tier
            .as_mut()
            .is_some_and(|t| t.read(io, x, (d, chunk)));
        if !started {
            let _: bool = self.release(x, chunk);
            return Err(StoreError::Busy);
        }
        self.counts.disk_reads += 1;
        Ok(chunk)
    }

    /// The read of disk chunk `d` into memory chunk `chunk` ended.
    ///
    /// The bytes are the block's if the chunk still keeps it, the read
    /// was whole and the bytes have the CRC-32C taken when they were
    /// written. A block whose bytes are not is dropped: a read that
    /// failed and a write that went wrong unseen end the same way.
    pub(super) fn read_done<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        (d, chunk): (u32, Extent),
        result: Result<u64, FileError>,
    ) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(was) = tier.disk.get(d).copied() else {
            return;
        };
        tier.disk.read_done(d);
        let there = was.state == Use::Kept;
        let whole = result == Ok(u64::from(was.len));
        let checks = longshore_crc::crc32c(&io.buf(chunk.buf())[..was.len as usize]) == was.crc;
        let ok = there && whole && checks;
        // How it ended: its block dropped meanwhile, the read failed,
        // bytes that are not the ones written, or the block's bytes.
        let ended = match (there, whole, checks) {
            (false, _, _) => &mut self.counts.disk_read_lost,
            (true, false, _) => &mut self.counts.disk_read_failed,
            (true, true, false) => &mut self.counts.disk_corrupt,
            (true, true, true) => &mut self.counts.disk_hits,
        };
        *ended += 1;
        if there && !ok {
            self.drop_disk(d);
        }
        // A caller that let go of the chunk meanwhile left it free: there
        // is then nothing to move the block into.
        if ok && self.policy.on_disk_hit(d) && x.hold(chunk).is_ok() {
            self.promote(d, chunk, was);
        }
        if let Some(t) = self.tier.as_mut() {
            let _: bool = t.events.push(StoreEvent::Read { chunk, ok });
        }
    }

    /// The block disk chunk `d` kept is in memory chunk `chunk`, which
    /// the store holds from here; the disk chunk is free.
    fn promote(&mut self, d: u32, chunk: Extent, was: DiskChunk) {
        let at = (chunk.buf().get() - self.first) as usize;
        let _: bool = self.blocks.put(was.key, Place::Memory(chunk));
        self.owners[at] = Owner {
            key: was.key,
            path: was.path,
            moving: Moving::No,
            rank: 0,
        };
        self.paths.get_mut(was.path).in_memory += 1;
        self.in_memory += 1;
        self.policy.on_disk_leave(d);
        if let Some(tier) = self.tier.as_mut() {
            tier.disk.give(d);
        }
        self.policy.on_memory_admit(at as u32);
        self.policy.on_memory_hit(at as u32);
        self.counts.promoted += 1;
    }
}
