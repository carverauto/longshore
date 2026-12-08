// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The bytes of the disk tier's log, and of the page that starts each
//! cache file. Integers are little endian. Nothing here does I/O.
//!
//! A log is a header, then records. A record is what one write appended:
//! the length of its entries, their CRC-32C, and the entries. An entry is
//! the object a path slot is of, a block added to a chunk, a chunk freed,
//! a block a planned stop saved from memory, the mark that ends such a
//! stop, what the next start wrote over that mark, or that a stop begins.
//!
//! A log names no version. A version is a number a store gives while it
//! runs; the next store numbers what it takes back anew. A block is tied
//! to its object by the slot of the path table the object was in, which
//! the next store gives it again.

pub(crate) use super::record::{record, seal, Record, RECORD_HEAD};

/// What a log starts with, and a cache file.
const LOG_MAGIC: [u8; 8] = *b"lngshrL\x01";
const FILE_MAGIC: [u8; 8] = *b"lngshrF\x01";

/// The format this build writes and reads. Another is not guessed at:
/// a log of format 1, whose paths kept no lines describing their objects,
/// is not taken back, and its tier starts cold once.
pub(crate) const FORMAT: u32 = 2;

/// The length a path's lines are written with when they are not known.
const HEADS_UNKNOWN: u16 = u16::MAX;

/// What a run is told apart by: 16 bytes.
pub(crate) type Id = [u8; 16];

/// The geometry of a disk tier: a log and cache files are of one tier
/// only if they agree on it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Shape {
    pub(crate) block: u32,
    /// Bytes at the start of each cache file before its first chunk.
    pub(crate) head: u32,
    pub(crate) chunks: u32,
    pub(crate) drives: u32,
}

/// Bytes read from a slice, front to back.
pub(super) struct Reader<'a>(pub(super) &'a [u8]);

impl<'a> Reader<'a> {
    pub(super) fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.bytes(2)?.try_into().ok()?))
    }

    pub(super) fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.bytes(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.bytes(8)?.try_into().ok()?))
    }

    fn id(&mut self) -> Option<Id> {
        self.bytes(16)?.try_into().ok()
    }

    fn shape(&mut self) -> Option<Shape> {
        Some(Shape {
            block: self.u32()?,
            head: self.u32()?,
            chunks: self.u32()?,
            drives: self.u32()?,
        })
    }
}

/// Bytes written into a slice, front to back. The slice is long enough:
/// each caller checks before it writes.
struct Writer<'a> {
    out: &'a mut [u8],
    at: usize,
}

impl Writer<'_> {
    fn bytes(&mut self, bytes: &[u8]) {
        self.out[self.at..self.at + bytes.len()].copy_from_slice(bytes);
        self.at += bytes.len();
    }

    fn shape(&mut self, shape: Shape) {
        for field in [shape.block, shape.head, shape.chunks, shape.drives] {
            self.bytes(&field.to_le_bytes());
        }
    }

    /// The CRC-32C of everything written so far, appended.
    fn crc(&mut self) {
        let crc = longshore_crc::crc32c(&self.out[..self.at]);
        self.bytes(&crc.to_le_bytes());
    }
}

/// `bytes` less its last four, if those are the CRC-32C of the rest.
fn checked(bytes: &[u8]) -> Option<&[u8]> {
    let (body, crc) = bytes.split_at_checked(bytes.len().checked_sub(4)?)?;
    (crc == longshore_crc::crc32c(body).to_le_bytes()).then_some(body)
}

/// The header of a log.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Header {
    pub(crate) shape: Shape,
    /// The boot the log was written in: a log of another boot is of
    /// writes the machine may have lost.
    pub(crate) boot: Id,
    /// The run that claimed the cache files the log is of.
    pub(crate) owner: Id,
}

impl Header {
    /// Bytes of a header.
    pub(crate) const LEN: usize = 64;

    /// Write the header at the start of `out`, which has room for it.
    pub(crate) fn put(&self, out: &mut [u8]) {
        let mut w = Writer { out, at: 0 };
        w.bytes(&LOG_MAGIC);
        w.bytes(&FORMAT.to_le_bytes());
        w.shape(self.shape);
        w.bytes(&self.boot);
        w.bytes(&self.owner);
        w.crc();
    }

    /// The header `bytes` start with, if they start with one of this
    /// format that checks.
    pub(crate) fn get(bytes: &[u8]) -> Option<Header> {
        let mut r = Reader(checked(bytes.get(..Header::LEN)?)?);
        if r.bytes(8)? != LOG_MAGIC || r.u32()? != FORMAT {
            return None;
        }
        Some(Header {
            shape: r.shape()?,
            boot: r.id()?,
            owner: r.id()?,
        })
    }
}

/// What starts a cache file: the run that claimed it, and which of the
/// tier's files it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Owner {
    pub(crate) shape: Shape,
    pub(crate) drive: u32,
    pub(crate) owner: Id,
}

impl Owner {
    /// Bytes of an owner.
    pub(crate) const LEN: usize = 52;

    /// Write the owner at the start of `out`, which has room for it.
    pub(crate) fn put(&self, out: &mut [u8]) {
        let mut w = Writer { out, at: 0 };
        w.bytes(&FILE_MAGIC);
        w.bytes(&FORMAT.to_le_bytes());
        w.shape(self.shape);
        w.bytes(&self.drive.to_le_bytes());
        w.bytes(&self.owner);
        w.crc();
    }

    /// The owner `bytes` start with, if they start with one of this
    /// format that checks.
    pub(crate) fn get(bytes: &[u8]) -> Option<Owner> {
        let mut r = Reader(checked(bytes.get(..Owner::LEN)?)?);
        if r.bytes(8)? != FILE_MAGIC || r.u32()? != FORMAT {
            return None;
        }
        Some(Owner {
            shape: r.shape()?,
            drive: r.u32()?,
            owner: r.id()?,
        })
    }
}

/// One thing a log says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Entry<'a> {
    /// Path slot `slot` is of this object from here: what the adds that
    /// name the slot are blocks of, until the slot is named again.
    Path {
        slot: u32,
        size: u64,
        origin: u16,
        etag: &'a [u8],
        key: &'a [u8],
        /// The lines that describe the object, as the path table keeps
        /// them, if they are known: what a hit is answered with, so that
        /// a start serves what it takes back without asking the origin.
        heads: Option<&'a [u8]>,
    },
    /// Block `block` of the object in path slot `slot` is in disk chunk
    /// `chunk`: its first `len` bytes, whose CRC-32C is `crc`.
    Add {
        slot: u32,
        block: u32,
        chunk: u32,
        len: u32,
        crc: u32,
    },
    /// Disk chunk `chunk` holds no block any more.
    Free { chunk: u32 },
    /// As [`Entry::Add`], for a block that was in memory when a planned
    /// stop wrote it to disk: the `rank`th it wrote, from 1, the most
    /// worth having back first.
    Saved {
        slot: u32,
        block: u32,
        chunk: u32,
        len: u32,
        crc: u32,
        rank: u32,
    },
    /// A planned stop ended here: every chunk the log names was synced,
    /// and the log up to this entry. Nothing follows it.
    Mark,
    /// Where a mark was, and is no more: the start that found the mark
    /// wrote this over it, and synced it, before it wrote anything else.
    /// It names the boot it was written in: until that boot ends, and
    /// while this log is still the one in place, no chunk has been
    /// written since the mark, and the log is as true as it was.
    Retracted { boot: Id },
    /// A planned stop begins: the places an earlier stop gave its blocks
    /// end here, and the saved blocks that follow are this stop's.
    Saving,
}

const PATH: u8 = 1;
const ADD: u8 = 2;
const FREE: u8 = 3;
const SAVED: u8 = 4;
const MARK: u8 = 5;
const RETRACTED: u8 = 6;
const SAVING: u8 = 7;

impl<'a> Entry<'a> {
    /// Bytes the entry takes.
    pub(crate) const fn len(&self) -> usize {
        match self {
            Entry::Path {
                etag, key, heads, ..
            } => {
                20 + etag.len()
                    + key.len()
                    + match heads {
                        Some(h) => h.len(),
                        None => 0,
                    }
            }
            Entry::Add { .. } => 21,
            Entry::Free { .. } => 5,
            Entry::Saved { .. } => 25,
            Entry::Retracted { .. } => 17,
            Entry::Mark | Entry::Saving => 1,
        }
    }

    /// Write the entry at the start of `out`, which has room for it.
    pub(crate) fn put(&self, out: &mut [u8]) {
        let mut w = Writer { out, at: 0 };
        match *self {
            Entry::Path {
                slot,
                size,
                origin,
                etag,
                key,
                heads,
            } => {
                w.bytes(&[PATH]);
                w.bytes(&slot.to_le_bytes());
                w.bytes(&size.to_le_bytes());
                w.bytes(&origin.to_le_bytes());
                w.bytes(&[etag.len() as u8]);
                w.bytes(&(key.len() as u16).to_le_bytes());
                let heads_len = heads.map_or(HEADS_UNKNOWN, |h| h.len() as u16);
                w.bytes(&heads_len.to_le_bytes());
                w.bytes(etag);
                w.bytes(key);
                w.bytes(heads.unwrap_or_default());
            }
            Entry::Add {
                slot,
                block,
                chunk,
                len,
                crc,
            } => {
                w.bytes(&[ADD]);
                for field in [slot, block, chunk, len, crc] {
                    w.bytes(&field.to_le_bytes());
                }
            }
            Entry::Free { chunk } => {
                w.bytes(&[FREE]);
                w.bytes(&chunk.to_le_bytes());
            }
            Entry::Saved {
                slot,
                block,
                chunk,
                len,
                crc,
                rank,
            } => {
                w.bytes(&[SAVED]);
                for field in [slot, block, chunk, len, crc, rank] {
                    w.bytes(&field.to_le_bytes());
                }
            }
            Entry::Mark => w.bytes(&[MARK]),
            Entry::Retracted { boot } => {
                w.bytes(&[RETRACTED]);
                w.bytes(&boot);
            }
            Entry::Saving => w.bytes(&[SAVING]),
        }
    }

    /// The entry `bytes` start with, and the bytes after it. `None` for a
    /// kind this format does not have, or an entry cut short.
    pub(crate) fn get(bytes: &'a [u8]) -> Option<(Entry<'a>, &'a [u8])> {
        let mut r = Reader(bytes);
        let entry = match r.u8()? {
            PATH => {
                let (slot, size, origin) = (r.u32()?, r.u64()?, r.u16()?);
                let (etag_len, key_len, heads_len) = (r.u8()?, r.u16()?, r.u16()?);
                let (etag, key) = (
                    r.bytes(usize::from(etag_len))?,
                    r.bytes(usize::from(key_len))?,
                );
                let heads = match heads_len {
                    HEADS_UNKNOWN => None,
                    len => Some(r.bytes(usize::from(len))?),
                };
                Entry::Path {
                    slot,
                    size,
                    origin,
                    etag,
                    key,
                    heads,
                }
            }
            ADD => Entry::Add {
                slot: r.u32()?,
                block: r.u32()?,
                chunk: r.u32()?,
                len: r.u32()?,
                crc: r.u32()?,
            },
            FREE => Entry::Free { chunk: r.u32()? },
            SAVED => Entry::Saved {
                slot: r.u32()?,
                block: r.u32()?,
                chunk: r.u32()?,
                len: r.u32()?,
                crc: r.u32()?,
                rank: r.u32()?,
            },
            MARK => Entry::Mark,
            RETRACTED => Entry::Retracted { boot: r.id()? },
            SAVING => Entry::Saving,
            _ => return None,
        };
        Some((entry, r.0))
    }
}

#[cfg(test)]
#[path = "format_props_tests.rs"]
mod props;
#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;
