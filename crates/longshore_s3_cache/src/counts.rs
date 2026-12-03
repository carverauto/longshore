// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a cache counts for the program that drives it. Read to report,
//! never to decide: under `--cfg longshore_explore` every count is 0.

use longshore_common::diag::Count;

/// A cache's counts since it was built.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Counts {
    pub(crate) accepted: Count,
    pub(crate) accept_failed: Count,
    pub(crate) closed: Count,
    pub(crate) requests: Count,
    pub(crate) busy: Count,
    pub(crate) bad: Count,
    pub(crate) stray: Count,
    pub(crate) reads: Count,
    pub(crate) refused: Count,
    pub(crate) memory_hits: Count,
    pub(crate) disk_hits: Count,
    pub(crate) misses: Count,
    pub(crate) body_bytes: Count,
    pub(crate) timed_out: Count,
    pub(crate) cut: Count,
    pub(crate) events_lost: Count,
    pub(crate) relayed: Count,
    pub(crate) listings: Count,
    pub(crate) writes_kept: Count,
    pub(crate) writes_forgotten: Count,
    pub(crate) streams: Count,
    pub(crate) shards_told: Count,
    pub(crate) hopped: Count,
    pub(crate) hops_failed: Count,
    pub(crate) stream_waits: Count,
    pub(crate) streams_cut: Count,
    pub(crate) listed: Count,
    pub(crate) parts_kept: Count,
    pub(crate) uploads_unkept: Count,
    pub(crate) uploads_dropped: Count,
    pub(crate) handshakes: Count,
    pub(crate) tls_failed: Count,
    pub(crate) passed: Count,
    pub(crate) passed_blocks: Count,
    pub(crate) notices: Count,
    pub(crate) undescribed: Count,
}

impl Counts {
    /// Connections accepted.
    #[must_use]
    pub const fn accepted(&self) -> u64 {
        self.accepted.get()
    }

    /// Accepts that failed.
    #[must_use]
    pub const fn accept_failed(&self) -> u64 {
        self.accept_failed.get()
    }

    /// Connections closed, by either side.
    #[must_use]
    pub const fn closed(&self) -> u64 {
        self.closed.get()
    }

    /// Request heads read whole.
    #[must_use]
    pub const fn requests(&self) -> u64 {
        self.requests.get()
    }

    /// Answers of 503 `SlowDown` sent whole.
    #[must_use]
    pub const fn busy(&self) -> u64 {
        self.busy.get()
    }

    /// Answers of 400 sent whole, to what could not be read as a request.
    #[must_use]
    pub const fn bad(&self) -> u64 {
        self.bad.get()
    }

    /// Completions in the cache's range of tokens that nothing in flight
    /// answered to. Always 0 unless the backend, or the routing of
    /// completions, is at fault.
    #[must_use]
    pub const fn stray(&self) -> u64 {
        self.stray.get()
    }

    /// Answers to GET and HEAD of an object sent whole: 200, 206 and
    /// 304.
    #[must_use]
    pub const fn reads(&self) -> u64 {
        self.reads.get()
    }

    /// Answers of the cache's own sent whole other than 503 `SlowDown`
    /// and 400: 403, 404, 412, 416, 500, 501 and 503
    /// `ServiceUnavailable`.
    #[must_use]
    pub const fn refused(&self) -> u64 {
        self.refused.get()
    }

    /// Pieces of a body whose block was found in memory.
    #[must_use]
    pub const fn memory_hits(&self) -> u64 {
        self.memory_hits.get()
    }

    /// Pieces of a body whose block was read from disk.
    #[must_use]
    pub const fn disk_hits(&self) -> u64 {
        self.disk_hits.get()
    }

    /// Pieces of a body whose block was fetched from the origin, or
    /// waited for a fetch of it.
    #[must_use]
    pub const fn misses(&self) -> u64 {
        self.misses.get()
    }

    /// Bytes of bodies the backend took.
    #[must_use]
    pub const fn body_bytes(&self) -> u64 {
        self.body_bytes.get()
    }

    /// Connections closed at a bound: a head that did not arrive in time,
    /// or a send that did not complete in time.
    #[must_use]
    pub const fn timed_out(&self) -> u64 {
        self.timed_out.get()
    }

    /// Answers cut off: their connection closed while they were sent.
    #[must_use]
    pub const fn cut(&self) -> u64 {
        self.cut.get()
    }

    /// Reports of the store not taken by the program before eight more
    /// came, and dropped.
    #[must_use]
    pub const fn events_lost(&self) -> u64 {
        self.events_lost.get()
    }

    /// Answers to calls relayed to the origin sent whole: the writes,
    /// and the listings, each with the origin's status.
    #[must_use]
    pub const fn relayed(&self) -> u64 {
        self.relayed.get()
    }

    /// Listings relayed and answered whole.
    #[must_use]
    pub const fn listings(&self) -> u64 {
        self.listings.get()
    }

    /// Writes the origin acknowledged whose body the cache kept as the
    /// new version: a PUT's, an upload's parts.
    #[must_use]
    pub const fn writes_kept(&self) -> u64 {
        self.writes_kept.get()
    }

    /// Writes after which the cache forgot the path: one it could not
    /// keep, one the origin failed, one whose outcome is not known.
    #[must_use]
    pub const fn writes_forgotten(&self) -> u64 {
        self.writes_forgotten.get()
    }

    /// Answers to the calls that tell a node's shards and the cluster's
    /// map.
    #[must_use]
    pub const fn shards_told(&self) -> u64 {
        self.shards_told.get()
    }

    /// Requests relayed to the shard that owns their key: a client that
    /// does not route to owners shows here.
    #[must_use]
    pub const fn hopped(&self) -> u64 {
        self.hopped.get()
    }

    /// Relays to an owner that failed: the owner could not be reached,
    /// or the exchange broke.
    #[must_use]
    pub const fn hops_failed(&self) -> u64 {
        self.hops_failed.get()
    }

    /// Bodies of more than a block relayed as they arrived.
    #[must_use]
    pub const fn streams(&self) -> u64 {
        self.streams.get()
    }

    /// Times such a body waited, its chunks all in use, for the origin to
    /// take a piece of it.
    #[must_use]
    pub const fn stream_waits(&self) -> u64 {
        self.stream_waits.get()
    }

    /// Such bodies the origin answered before they were whole: the client
    /// answered as it answered, the rest of the body not read.
    #[must_use]
    pub const fn streams_cut(&self) -> u64 {
        self.streams_cut.get()
    }

    /// Objects whose ETag and size the cache learned from a listing.
    #[must_use]
    pub const fn listed(&self) -> u64 {
        self.listed.get()
    }

    /// Parts of uploads kept in the chunks they were received into.
    #[must_use]
    pub const fn parts_kept(&self) -> u64 {
        self.parts_kept.get()
    }

    /// Uploads begun that the cache had no room to keep.
    #[must_use]
    pub const fn uploads_unkept(&self) -> u64 {
        self.uploads_unkept.get()
    }

    /// Uploads let go of, and their parts, for going too long without a
    /// part or their end, or at a stop.
    #[must_use]
    pub const fn uploads_dropped(&self) -> u64 {
        self.uploads_dropped.get()
    }

    /// TLS handshakes completed.
    #[must_use]
    pub const fn handshakes(&self) -> u64 {
        self.handshakes.get()
    }

    /// Connections closed for TLS: a handshake that failed or was cut
    /// off, a record that did not open, an alert.
    #[must_use]
    pub const fn tls_failed(&self) -> u64 {
        self.tls_failed.get()
    }

    /// Reads answered without caching: of keys under no mode, or of
    /// keys a write was at the origin for. Each is among the reads.
    #[must_use]
    pub const fn passed(&self) -> u64 {
        self.passed.get()
    }

    /// Blocks fetched for reads relayed without caching, and let go of
    /// once sent.
    #[must_use]
    pub const fn passed_blocks(&self) -> u64 {
        self.passed_blocks.get()
    }

    /// Notices taken from clients that wrote an object at the origin.
    #[must_use]
    pub const fn notices(&self) -> u64 {
        self.notices.get()
    }

    /// Reads relayed without caching because the headers that describe
    /// their object did not fit the room the store keeps for them, or
    /// came cut short. Each is among the reads relayed.
    #[must_use]
    pub const fn undescribed(&self) -> u64 {
        self.undescribed.get()
    }
}
