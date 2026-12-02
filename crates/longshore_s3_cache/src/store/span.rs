// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Block arithmetic: which blocks hold a range of an object's bytes, and
//! which bytes of each. Block `k` of an object is its bytes
//! `[k * block, (k + 1) * block)`; its last block is shorter unless the
//! object's size is a multiple of the block.

/// How many blocks an object of `size` bytes has.
#[must_use]
pub const fn block_count(size: u64, block: u32) -> u64 {
    size.div_ceil(block as u64)
}

/// The length of block `n` of an object of `size` bytes: `block`, less for
/// the last, and 0 for a block the object does not have.
#[must_use]
pub fn block_len(size: u64, block: u32, n: u64) -> u32 {
    let start = n.saturating_mul(u64::from(block));
    size.saturating_sub(start).min(u64::from(block)) as u32
}

/// The part of one block that a range of bytes lies in.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Piece {
    block: u64,
    off: u32,
    len: u32,
}

impl Piece {
    /// The block's number.
    #[must_use]
    pub const fn block(&self) -> u64 {
        self.block
    }

    /// Where in the block the range's bytes start.
    #[must_use]
    pub const fn off(&self) -> u32 {
        self.off
    }

    /// How many bytes of the range the block holds: never 0.
    #[must_use]
    pub const fn bytes(&self) -> u32 {
        self.len
    }
}

/// The pieces of a range of bytes, block by block, in order.
#[derive(Clone, Copy, Debug)]
pub struct Pieces {
    /// The next byte to place, and the one past the last.
    at: u64,
    end: u64,
    block: u32,
}

/// The pieces of bytes `first..=last` of an object of `size` bytes, cut at
/// the object's end. None when the range starts at or past the end, or
/// ends before it starts.
#[must_use]
pub fn pieces(first: u64, last: u64, size: u64, block: u32) -> Pieces {
    let end = last.saturating_add(1).min(size);
    Pieces {
        at: first,
        end: end.max(first),
        block,
    }
}

impl Iterator for Pieces {
    type Item = Piece;

    fn next(&mut self) -> Option<Piece> {
        if self.at >= self.end {
            return None;
        }
        let size = u64::from(self.block);
        let (block, off) = (self.at / size, self.at % size);
        let len = (size - off).min(self.end - self.at);
        self.at += len;
        Some(Piece {
            block,
            off: off as u32,
            len: len as u32,
        })
    }
}
