// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of the simulated disk goes into a digest. The disk allocates all of
//! its room when it is built (data for every file at its largest, name
//! arenas, a write log), and a digest is taken at every quiet point of
//! every replay, so only what can change what the disk does next goes in:
//! each used file's bytes up to the size a read can reach (a file that
//! grows has its gap zeroed first, a slot is zeroed when it is taken, and a
//! read past that size is zero-filled), poisoned bytes only where their
//! mask is set, names up to their lengths, the write log's live entries
//! and the bytes they hold. Scratch buffers, filled before every use, and
//! the fixed sizes are left out.
//!
//! A file's bytes go in as their own digest, kept beside the slot until a
//! write, a poisoning, a corruption or a power loss changes the slot: most
//! quiet points change no file, and rehashing every file at each of them
//! was most of what an exploration of the cache cost. With
//! `LONGSHORE_DIGEST_CHECK` set, every kept digest is recomputed and must
//! match, so a change that forgot to mark its slot is found at once.

use super::SimDisk;
use crate::sim::digest::{Digest, Digester};

impl Digest for SimDisk {
    fn digest(&self, d: &mut Digester) {
        let SimDisk {
            // Fixed when the disk is built.
            max_bytes_per_file,
            mask_stride: _,
            max_name_len: _,
            sector_size: _,
            max_log_entries: _,
            inodes,
            data_used,
            // The files' bytes, by `file`.
            durable_data: _,
            poisoned_data: _,
            poisoned_mask: _,
            poisoned_eof,
            file_digest: _,
            names,
            name_bytes,
            durable_names,
            durable_name_bytes,
            open_slots,
            log_entries,
            log_len,
            log_bytes,
            log_bytes_used,
            log_arena_tail,
            dir_log,
            dir_log_len,
            dir_arena_used,
            dir_name_arena,
            read_errors,
            // Only says what was done: the bytes it left are the files'.
            misdirected: _,
            misdirected_writes: _,
            misdirected_reads: _,
            // Filled before every use.
            scratch_a: _,
            scratch_b: _,
            durable_scratch_a: _,
            durable_scratch_b: _,
            next_ino,
        } = self;
        d.add(&inodes);
        d.add(&data_used);
        d.add(&poisoned_eof);
        for inode in inodes.iter().filter(|i| i.used && !i.is_dir) {
            let slot = inode.data_idx as usize;
            let poisoned = poisoned_eof[slot].unwrap_or(0);
            let reach = (inode.durable_size.max(poisoned) as usize).min(*max_bytes_per_file);
            d.add(&slot);
            d.add(&self.file(slot, reach));
        }
        d.add(&names);
        d.sparse(name_bytes, 0, name_bytes.len());
        d.add(&durable_names);
        d.sparse(durable_name_bytes, 0, durable_name_bytes.len());
        d.add(&open_slots);
        let live = &log_entries[..*log_len];
        d.add(&live);
        for e in live {
            if let super::log::LogKind::Write { len, buf_off, .. } = e.kind {
                d.add(&log_bytes[buf_off..buf_off + len as usize]);
            }
        }
        d.add(&log_bytes_used);
        d.add(&log_arena_tail);
        d.add(&dir_log[..*dir_log_len]);
        d.add(&dir_arena_used);
        d.sparse(dir_name_arena, 0, dir_name_arena.len());
        d.add(&read_errors);
        d.add(&next_ino);
    }
}

impl SimDisk {
    /// Data slot `slot`'s digest, its bytes up to `reach` and its poisoned
    /// overlay: the one kept for it while it covers as much, or a new one.
    fn file(&self, slot: usize, reach: usize) -> u128 {
        let (max, stride) = (self.max_bytes_per_file, self.mask_stride);
        let base = slot * max;
        let of_file = || {
            let mut f = Digester::new();
            f.add(&self.durable_data[base..base + reach]);
            let mask = &self.poisoned_mask[slot * stride..(slot + 1) * stride];
            if mask.iter().any(|&m| m != 0) {
                f.sparse(mask, 0, mask.len());
                f.sparse(&self.poisoned_data, base, base + max);
            }
            f.digest()
        };
        let kept = self.file_digest[slot]
            .get()
            .filter(|(r, _)| *r == reach as u64);
        match kept {
            Some((_, kept)) => {
                if checking() {
                    assert_eq!(
                        kept,
                        of_file(),
                        "the digest kept for data slot {slot} is stale: a change to it did \
                         not mark it"
                    );
                }
                kept
            }
            None => {
                let fresh = of_file();
                self.file_digest[slot].set(Some((reach as u64, fresh)));
                fresh
            }
        }
    }
}

/// Whether every kept file digest is checked against a fresh one.
fn checking() -> bool {
    static CHECKING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CHECKING.get_or_init(|| std::env::var_os("LONGSHORE_DIGEST_CHECK").is_some())
}

impl SimDisk {
    /// Data slot `di` changed: its kept digest is computed again.
    pub(super) fn stale(&self, di: usize) {
        if let Some(kept) = self.file_digest.get(di) {
            kept.set(None);
        }
    }

    /// Every data slot may have changed.
    pub(super) fn stale_all(&self) {
        for kept in self.file_digest.iter() {
            kept.set(None);
        }
    }
}
