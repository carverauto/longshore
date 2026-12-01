// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The multipart uploads whose parts the cache keeps: a fixed table, each
//! entry an upload in progress and a fixed row of its parts, each part in
//! the chunk it was received into and stored from.
//!
//! An upload is entered when the origin says it has begun. A part the
//! origin stored is kept under its number, in place of one kept before
//! under the same number. When the origin acknowledges the upload's
//! completion, and the completion lists exactly the parts kept, from 1
//! on, each but the last a whole block, the parts become the new
//! version's blocks, in order: nothing is copied. Anything else lets go
//! of them: a part past the row (the upload is spoiled, and kept no
//! more), a completion that lists other parts, an abort, an upload that
//! goes without a part or its end for longer than the cache allows.
//!
//! The table only keeps; what lets go of a chunk is the caller's, which
//! is handed each chunk to release.

use longshore_common::io::extents::Extent;
use longshore_s3::multipart::{PartTag, UploadId, PART_TAG_MAX};

/// Where an upload's entry is in its life.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Up {
    /// No upload.
    Free,
    /// Its parts are kept as they come.
    Open,
    /// A part could not be kept: none is, and its completion keeps
    /// nothing.
    Spoiled,
}

/// An upload in progress.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Upload {
    pub(crate) up: Up,
    pub(crate) origin: u16,
    /// The key's length, at the start of the entry's room for one.
    pub(crate) key_len: u32,
    pub(crate) id: Option<UploadId>,
    /// When it began, or a part of it was last kept, on the backend's
    /// clock.
    pub(crate) since: u64,
}

impl Upload {
    const FREE: Upload = Upload {
        up: Up::Free,
        origin: 0,
        key_len: 0,
        id: None,
        since: 0,
    };
}

/// A part kept: its chunk, its length and the tag the origin gave it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Kept {
    pub(crate) chunk: Option<Extent>,
    pub(crate) len: u32,
    pub(crate) tag: Option<PartTag>,
}

impl Kept {
    const NONE: Kept = Kept {
        chunk: None,
        len: 0,
        tag: None,
    };
}

/// The table of uploads.
pub(crate) struct Uploads {
    pub(crate) table: Box<[Upload]>,
    /// `parts` places an upload, in its table's order.
    pub(crate) kept: Box<[Kept]>,
    /// `key_max` bytes an upload, for its key.
    pub(crate) keys: Box<[u8]>,
    pub(crate) parts: u32,
    pub(crate) key_max: u32,
}

impl Uploads {
    /// A table of `uploads` uploads of `parts` parts each, of keys of up
    /// to `key_max` bytes.
    pub(crate) fn new(uploads: u32, parts: u32, key_max: u32) -> Uploads {
        let (n, p, k) = (uploads as usize, parts as usize, key_max as usize);
        Uploads {
            table: vec![Upload::FREE; n].into_boxed_slice(),
            kept: vec![Kept::NONE; n * p].into_boxed_slice(),
            keys: vec![0; n * k].into_boxed_slice(),
            parts,
            key_max,
        }
    }

    /// The key of upload `u`.
    pub(crate) fn key(&self, u: usize) -> &[u8] {
        let from = u * self.key_max as usize;
        &self.keys[from..from + self.table[u].key_len as usize]
    }

    /// The parts of upload `u`.
    pub(crate) fn parts_of(&self, u: usize) -> &[Kept] {
        let p = self.parts as usize;
        &self.kept[u * p..(u + 1) * p]
    }

    /// The upload of `key` of `origin` named `id`, if the table keeps it.
    pub(crate) fn find(&self, origin: u16, key: &[u8], id: &UploadId) -> Option<usize> {
        (0..self.table.len()).find(|u| {
            let e = &self.table[*u];
            e.up != Up::Free
                && e.origin == origin
                && e.id.as_ref() == Some(id)
                && self.key(*u) == key
        })
    }

    /// Keep the upload `id` of `key` of `origin`, begun at `now`, if
    /// there is room. Whether there was.
    pub(crate) fn open(&mut self, (origin, key): (u16, &[u8]), id: &UploadId, now: u64) -> bool {
        let free = self.table.iter().position(|e| e.up == Up::Free);
        let Some(u) = free.filter(|_| key.len() <= self.key_max as usize) else {
            return false;
        };
        let from = u * self.key_max as usize;
        self.keys[from..from + key.len()].copy_from_slice(key);
        self.table[u] = Upload {
            up: Up::Open,
            origin,
            key_len: key.len() as u32,
            id: Some(*id),
            since: now,
        };
        true
    }

    /// Keep `chunk`, a part of `len` bytes numbered `number` that the
    /// origin stored with `tag`, under open upload `u` at `now`; a part
    /// kept before under the number is handed to `release`. The chunk
    /// back if it is not kept: the upload is not open, or the number is
    /// past its row, which spoils it.
    pub(crate) fn keep(
        &mut self,
        (u, number): (usize, u16),
        (chunk, len, tag): (Extent, u32, PartTag),
        now: u64,
        release: &mut impl FnMut(Extent),
    ) -> Result<(), Extent> {
        if self.table[u].up != Up::Open {
            return Err(chunk);
        }
        let n = usize::from(number);
        if n == 0 || n > self.parts as usize {
            self.spoil(u, release);
            return Err(chunk);
        }
        let place = &mut self.kept[u * self.parts as usize + n - 1];
        if let Some(old) = place.chunk.replace(chunk) {
            release(old);
        }
        (place.len, place.tag) = (len, Some(tag));
        self.table[u].since = now;
        Ok(())
    }

    /// Let go of every part of upload `u`, and keep none from now on.
    pub(crate) fn spoil(&mut self, u: usize, release: &mut impl FnMut(Extent)) {
        self.drop_parts(u, release);
        self.table[u].up = Up::Spoiled;
    }

    /// Forget upload `u` and let go of its parts.
    pub(crate) fn free(&mut self, u: usize, release: &mut impl FnMut(Extent)) {
        self.drop_parts(u, release);
        self.table[u] = Upload::FREE;
    }

    fn drop_parts(&mut self, u: usize, release: &mut impl FnMut(Extent)) {
        let p = self.parts as usize;
        for place in &mut self.kept[u * p..(u + 1) * p] {
            if let Some(chunk) = place.chunk.take() {
                release(chunk);
            }
            *place = Kept::NONE;
        }
    }

    /// The first upload that has gone `ns` or longer without a part or
    /// its end at `now`.
    pub(crate) fn stale(&self, now: u64, ns: u64) -> Option<usize> {
        let old = |e: &Upload| e.up != Up::Free && now.saturating_sub(e.since) >= ns;
        self.table.iter().position(old)
    }

    /// Whether any upload is kept.
    pub(crate) fn any(&self) -> bool {
        self.table.iter().any(|e| e.up != Up::Free)
    }

    /// Every chunk the table holds.
    pub(crate) fn held(&self) -> impl Iterator<Item = Extent> + '_ {
        self.kept.iter().filter_map(|k| k.chunk)
    }
}

/// The parts of upload `kept` that `manifest`, a completion's document,
/// lists, as they are to become an object's blocks of `block` bytes:
/// how many, and their bytes all told. `None` unless it lists exactly
/// the parts kept, numbered from 1 in order, at the tags the origin gave
/// them, and each but the last is a whole block.
pub(crate) fn listed(manifest: &[u8], kept: &[Kept], block: u32) -> Option<(usize, u64)> {
    let (mut n, mut total, mut rest) = (0usize, 0u64, manifest);
    while let Some(at) = find(rest, b"<Part>") {
        let len = find(&rest[at..], b"</Part>")?;
        let part = &rest[at + 6..at + len];
        rest = &rest[at + len + 7..];
        let number = element(part, b"PartNumber")?;
        if number.is_empty() || number.len() > 5 || !number.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let number = number
            .iter()
            .fold(0usize, |v, d| v * 10 + usize::from(d - b'0'));
        let k = kept.get(n).filter(|_| number == n + 1)?;
        let mut tag = [0u8; PART_TAG_MAX + 16];
        let tag_len = longshore_s3::list::unescape(element(part, b"ETag")?, &mut tag)?;
        let ours = k.tag.filter(|_| k.chunk.is_some())?;
        if unquoted(&tag[..tag_len]) != unquoted(ours.as_bytes()) {
            return None;
        }
        n += 1;
        total += u64::from(k.len);
    }
    let whole = kept[..n.saturating_sub(1)].iter().all(|k| k.len == block);
    (n > 0 && whole && kept[n - 1].len > 0).then_some((n, total))
}

/// `tag` without the quotes around it, if it has them: a client may
/// list a part's tag with or without.
fn unquoted(tag: &[u8]) -> &[u8] {
    match tag {
        [b'"', inner @ .., b'"'] => inner,
        _ => tag,
    }
}

/// Where `needle` first is in `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The text of the first `<name>` element of `xml`.
fn element<'a>(xml: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let open = find(xml, name)?;
    let (lt, after) = (open.checked_sub(1)?, open + name.len());
    if xml[lt] != b'<' || xml.get(after) != Some(&b'>') {
        return None;
    }
    let text = &xml[after + 1..];
    let end = find(text, b"</")?;
    Some(&text[..end])
}

#[cfg(test)]
#[path = "uploads_tests.rs"]
mod tests;
