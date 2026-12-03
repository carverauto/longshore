// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a fetch works on, and why one is not asked for.

use crate::store::{Placement, Store};
use longshore_common::io::extents::Extents;
use longshore_common::io::Io;
use longshore_s3::s3::{SubmitError, S3};

/// What a fetch works on: the backend, the cache's store with the holds
/// on its chunks, and the stores of the origins on the same backend.
pub struct Parts<'a, IO: Io, P: Placement> {
    pub(super) io: &'a mut IO,
    pub(super) x: &'a mut Extents,
    pub(super) store: &'a mut Store<P>,
    pub(super) s3: &'a mut [S3],
}

impl<'a, IO: Io, P: Placement> Parts<'a, IO, P> {
    /// The backend `io`, the cache's `store` with the holds `x` on its
    /// chunks, and the stores of the origins: a path of origin `n` is
    /// fetched through `origins[n]`.
    pub const fn new(
        io: &'a mut IO,
        x: &'a mut Extents,
        store: &'a mut Store<P>,
        origins: &'a mut [S3],
    ) -> Parts<'a, IO, P> {
        let s3 = origins;
        Parts { io, x, store, s3 }
    }
}

/// Why a fetch was not asked for. Nothing was sent, and nobody waits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FillError {
    /// The key is empty, longer than the fills keep, or not UTF-8. One
    /// that only the origin's store finds too long, once it is encoded,
    /// is refused by it ([`FillError::Refused`]).
    Key,
    /// The path is of an origin the fills were given no store of.
    Origin,
    /// The path is not known, or is at another version than the one
    /// named: the object changed or was forgotten. The request looks
    /// again.
    Stale,
    /// The version has no such block.
    NoSuchBlock,
    /// As many fetches are in flight as the fills are planned for, and
    /// as many wait as they have room for; or as many have ended with
    /// answers still to be taken as may be in flight or wait.
    Fills,
    /// As many requests wait as the fills are planned for.
    Waiters,
    /// The cache's store had no chunk to fetch into: every one is being
    /// read or written. Nothing was asked; the caller may ask again once
    /// a write to disk has ended and freed one.
    Chunk,
    /// The origin's store receives bodies longer than a block, and is
    /// told no other length of a chunk: a fetch could be written past
    /// its own. A store that fills a cache is configured with a buffer
    /// size of at most the cache's block.
    Buffer,
    /// The origin's store took no request, and why: it has as many in
    /// progress as it takes, or the key or the version's ETag is one it
    /// cannot send.
    Refused(SubmitError),
}
