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

use super::SimDisk;
use crate::sim::digest::{Digest, Digester};
use core::hash::Hasher;

impl Digest for SimDisk {
    fn digest(&self, d: &mut Digester) {
        let SimDisk {
            // Fixed when the disk is built.
            max_bytes_per_file,
            mask_stride,
            max_name_len: _,
            sector_size: _,
            max_log_entries: _,
            inodes,
            data_used,
            durable_data,
            poisoned_data,
            poisoned_mask,
            poisoned_eof,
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
            let base = slot * max_bytes_per_file;
            let poisoned = poisoned_eof[slot].unwrap_or(0);
            let reach = (inode.durable_size.max(poisoned) as usize).min(*max_bytes_per_file);
            d.add(&slot);
            d.add(&durable_data[base..base + reach]);
            let mask = &poisoned_mask[slot * mask_stride..(slot + 1) * mask_stride];
            if mask.iter().any(|&m| m != 0) {
                sparse(mask, d);
                sparse(&poisoned_data[base..base + max_bytes_per_file], d);
            }
        }
        d.add(&names);
        sparse(name_bytes, d);
        d.add(&durable_names);
        sparse(durable_name_bytes, d);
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
        sparse(dir_name_arena, d);
        d.add(&read_errors);
        d.add(&next_ino);
    }
}

/// `bytes` as its nonzero words with their offsets, then its length: every
/// byte fixed, the zeros only read.
fn sparse<H: Hasher>(bytes: &[u8], h: &mut H) {
    let (words, rest) = bytes.as_chunks::<8>();
    for (i, w) in words.iter().enumerate() {
        let w = u64::from_le_bytes(*w);
        if w != 0 {
            h.write_usize(i);
            h.write_u64(w);
        }
    }
    for (i, &b) in rest.iter().enumerate() {
        if b != 0 {
            h.write_usize(words.len() * 8 + i);
            h.write_u8(b);
        }
    }
    h.write_usize(usize::MAX);
    h.write_usize(bytes.len());
}
