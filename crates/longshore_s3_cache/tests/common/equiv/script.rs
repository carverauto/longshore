// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The script of a run: operations decoded two bytes at a time, from the
//! fuzzer's input or from a seeded sequence, so that the fuzz target and
//! the seeded test run the same harness on the same decoding.

use super::{BLOCK, KEYS, MS};

/// Where a script's bytes come from.
pub trait Source {
    /// The next byte, or `None`: the script has ended.
    fn next(&mut self) -> Option<u8>;
}

/// The fuzzer's input, read from the front.
pub struct Bytes<'a>(pub &'a [u8]);

impl Source for Bytes<'_> {
    fn next(&mut self) -> Option<u8> {
        let (first, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(*first)
    }
}

/// `left` bytes drawn from a seed: a xorshift sequence.
pub struct Seeded {
    state: u64,
    left: u32,
}

impl Seeded {
    pub fn new(seed: u64, left: u32) -> Seeded {
        Seeded {
            state: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            left,
        }
    }
}

impl Source for Seeded {
    fn next(&mut self) -> Option<u8> {
        self.left = self.left.checked_sub(1)?;
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        Some((x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 56) as u8)
    }
}

/// A range a read asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Range {
    /// `bytes=FIRST-LAST`.
    Span(u64, u64),
    /// `bytes=-N`: the last `N` bytes.
    Suffix(u64),
    /// `bytes=FIRST-`.
    From(u64),
}

impl Range {
    /// Its `Range` header line.
    pub fn line(self) -> String {
        match self {
            Range::Span(first, last) => format!("Range: bytes={first}-{last}\r\n"),
            Range::Suffix(n) => format!("Range: bytes=-{n}\r\n"),
            Range::From(first) => format!("Range: bytes={first}-\r\n"),
        }
    }

    /// The bytes it names of an object of `len` bytes, first and last;
    /// `None`: it names none, and is answered 416.
    pub fn resolve(self, len: u64) -> Option<(u64, u64)> {
        let (first, last) = match self {
            Range::Span(first, last) => (first, last.min(len.checked_sub(1)?)),
            Range::Suffix(n) => (len.checked_sub(n.min(len))?, len.checked_sub(1)?),
            Range::From(first) => (first, len.checked_sub(1)?),
        };
        (first <= last && first < len).then_some((first, last))
    }
}

/// The ranges a read may ask for: within the first block, across the
/// first boundary, the end, from a point on, across the second boundary
/// (past the end of most objects), and one byte.
pub const RANGES: [Range; 6] = [
    Range::Span(0, 99),
    Range::Span(BLOCK as u64 - 10, BLOCK as u64 + 9),
    Range::Suffix(50),
    Range::From(300),
    Range::Span(2 * BLOCK as u64 - 1, 2 * BLOCK as u64 + 3),
    Range::Span(5_000, 5_000),
];

/// The sizes an object is written at: through the cache, one of the
/// first three, since a PUT of more than a block is refused (more is a
/// multipart upload); around it, any.
pub const SIZES: [usize; 5] = [
    1,
    700,
    BLOCK as usize,
    BLOCK as usize + 300,
    2 * BLOCK as usize + 5,
];

/// What a read asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Whole,
    Head,
    Part(Range),
}

/// One thing a script does. `client` is 0 or 1, `key` an index of
/// [`KEYS`], `size` one of [`SIZES`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    /// A read through the cache.
    Read {
        client: usize,
        key: usize,
        shape: Shape,
    },
    /// A PUT through the cache.
    Put {
        client: usize,
        key: usize,
        size: usize,
    },
    /// A DELETE through the cache.
    Delete { client: usize, key: usize },
    /// A client's notice that it wrote `key` around the cache.
    Notice { client: usize, key: usize },
    /// The object written at the origin around the cache, at once.
    Around { key: usize, size: usize },
    /// A DELETE sent to the origin around the cache.
    Erase { key: usize },
    /// The backend steps this many times.
    Steps(u32),
    /// This much of the backend's time passes.
    Pass(u64),
    /// Every request in flight is answered.
    Settle,
    /// The cache's process is killed and started again, its disk kept.
    Restart,
    /// The origin treats an upcoming request so: an index of
    /// `world::BEHAVIORS`.
    Misbehave(usize),
}

/// The next operation of `source`, its keys drawn from `keys`; `None`
/// once the script has ended.
pub fn next(source: &mut dyn Source, keys: &[usize]) -> Option<Op> {
    let (a, b) = (source.next()?, source.next()?);
    let key = keys[usize::from(a >> 4) % keys.len()];
    let (client, arg) = (usize::from(b & 1), usize::from(b >> 1));
    let size = SIZES[arg % SIZES.len()];
    Some(match a & 15 {
        0..=5 => Op::Read {
            client,
            key,
            shape: match arg % (2 + RANGES.len()) {
                0 => Shape::Whole,
                1 => Shape::Head,
                n => Shape::Part(RANGES[n - 2]),
            },
        },
        6 | 7 => Op::Put {
            client,
            key,
            size: SIZES[arg % 3],
        },
        8 if client == 0 => Op::Delete { client, key },
        8 => Op::Around { key, size },
        9 => Op::Notice { client, key },
        10 => Op::Around { key, size },
        11 if client == 0 => Op::Erase { key },
        11 => Op::Around { key, size },
        12 => Op::Steps(arg as u32 % 16 + 1),
        13 => Op::Pass((arg as u64 % 8 + 1) * 50 * MS),
        14 if client == 0 => Op::Settle,
        14 => Op::Misbehave(arg),
        _ => Op::Restart,
    })
}

/// The indices of [`KEYS`], all of them.
pub const ALL: [usize; KEYS.len()] = [0, 1, 2, 3, 4, 5];
