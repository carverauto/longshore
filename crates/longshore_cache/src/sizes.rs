// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! How large a cache is: what [`crate::CacheConfig::plan`] adds to `Limits`.

use crate::fill::FillSizes;
use crate::store::StoreSizes;

/// Pieces of one answer's body on their way at once, unless set.
pub const WINDOW_DEFAULT: u32 = 4;
/// The most pieces of one answer's body on their way at once.
pub const WINDOW_MOST: u32 = 16;
/// Chunks one body of more than a block holds at most while it is
/// relayed as it arrives, unless set.
pub const STREAM_CHUNKS_DEFAULT: u32 = 4;
/// The fewest and the most chunks one body relayed as it arrives holds.
pub const STREAM_CHUNKS_MIN: u32 = 2;
/// See [`STREAM_CHUNKS_MIN`].
pub const STREAM_CHUNKS_MOST: u32 = 16;
/// How long a request's head may take to arrive whole, from when the
/// cache began to read it, unless set: twenty seconds.
pub const HEAD_NS_DEFAULT: u64 = 20_000_000_000;
/// How long a send of an answer may go without a completion, unless set:
/// twenty seconds.
pub const ANSWER_NS_DEFAULT: u64 = 20_000_000_000;
/// How often the cache tells its origins' stores the time, unless set:
/// every ten milliseconds.
pub const TICK_NS_DEFAULT: u64 = 10_000_000;
/// Fetches from the origins in flight at once, and waiting, unless the
/// fills are given: eight each, and two second requests of slow ones.
pub const FILLS_DEFAULT: u32 = 8;

/// Multipart uploads whose parts the cache keeps at once, unless set.
pub const UPLOADS_DEFAULT: u32 = 4;
/// Parts the cache keeps of one upload, unless set: an upload of more
/// is relayed, and not kept.
pub const PARTS_DEFAULT: u32 = 16;
/// How long an upload whose parts the cache keeps may go without a part
/// or its end, unless set: a minute. Past it its parts are let go of.
pub const UPLOAD_NS_DEFAULT: u64 = 60_000_000_000;

/// The smallest TLS buffer: room for two whole records, as
/// `longshore_stream` needs.
pub const TLS_BUFFER_MIN: u32 = 2 * (16_384 + 22 + 256);
/// The size the pool's large class is taken at for TLS buffers when
/// nothing else has it: 64 KiB. Also the most sealed before each send.
pub const TLS_BUFFER_DEFAULT: u32 = 64 * 1024;

/// The counts a cache is planned with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CacheSizes {
    pub(crate) conns: u32,
    pub(crate) token_base: u64,
    pub(crate) store: StoreSizes,
    /// `None` for the plan's own.
    pub(crate) fills: Option<FillSizes>,
    pub(crate) origins: u16,
    pub(crate) origin_conns: u32,
    pub(crate) origin_requests: u32,
    pub(crate) window: u32,
    pub(crate) stream_chunks: u32,
    pub(crate) shards: bool,
    pub(crate) head_ns: u64,
    pub(crate) answer_ns: u64,
    pub(crate) tick_ns: u64,
    pub(crate) uploads: u32,
    pub(crate) parts: u32,
    pub(crate) upload_ns: u64,
    /// Serve TLS: two TLS buffers a connection are planned.
    pub(crate) tls: bool,
}

impl CacheSizes {
    /// `conns` client connections at once, served from a store of
    /// `store`. No origin; fills of the plan's own; tokens from 0; the
    /// bounds and the window unless set.
    #[must_use]
    pub const fn new(conns: u32, store: StoreSizes) -> CacheSizes {
        CacheSizes {
            conns,
            token_base: 0,
            store,
            fills: None,
            origins: 0,
            origin_conns: 0,
            origin_requests: 0,
            window: WINDOW_DEFAULT,
            stream_chunks: STREAM_CHUNKS_DEFAULT,
            shards: false,
            head_ns: HEAD_NS_DEFAULT,
            answer_ns: ANSWER_NS_DEFAULT,
            tick_ns: TICK_NS_DEFAULT,
            uploads: UPLOADS_DEFAULT,
            parts: PARTS_DEFAULT,
            upload_ns: UPLOAD_NS_DEFAULT,
            tls: false,
        }
    }

    /// Serve TLS 1.3 to every client: each connection takes two buffers
    /// of the pool's large class, of at least [`TLS_BUFFER_MIN`] bytes,
    /// for the records it seals and those it opens. The class is taken at
    /// [`TLS_BUFFER_DEFAULT`] if nothing else has it; if something does,
    /// at its size. Give the cache its certificate with `Cache::with_tls`.
    ///
    /// A body sent over TLS is sealed from its chunk into the
    /// connection's send buffer and sent from there: that is the one copy
    /// on the serving path, and it costs about 130 ms of CPU a GB against
    /// 29 for a zero-copy send in the clear. The fast path is plain HTTP
    /// on a network that encrypts below it. A body received over TLS is
    /// opened from the connection's receive buffer straight into its
    /// chunk.
    ///
    /// A cache built without the `tls` feature refuses the plan
    /// ([`crate::ConfigError::Tls`]).
    #[must_use]
    pub const fn with_tls(mut self) -> CacheSizes {
        self.tls = true;
        self
    }

    /// The first backend token the cache uses; it takes
    /// [`crate::CacheConfig::tokens`] from there.
    #[must_use]
    pub const fn with_token_base(mut self, base: u64) -> CacheSizes {
        self.token_base = base;
        self
    }

    /// The fills: how many fetches from the origins are in flight at
    /// once, wait, and are raced, and how many requests wait for them.
    /// Unset: [`FILLS_DEFAULT`] in flight and as many waiting, two raced,
    /// and room for every piece of every connection to wait. Their keys
    /// are as long as the store's.
    #[must_use]
    pub const fn with_fills(mut self, fills: FillSizes) -> CacheSizes {
        self.fills = Some(fills);
        self
    }

    /// `count` origins, each an S3 store whose HTTP client keeps `conns`
    /// connections and takes `requests` operations at once: at least as
    /// many as the fills may have at it. Those past the fills' are the
    /// calls relayed to the origin at once (writes and listings); with
    /// none past them, each is answered `503 SlowDown`.
    #[must_use]
    pub const fn with_origins(mut self, count: u16, conns: u32, requests: u32) -> CacheSizes {
        (self.origins, self.origin_conns, self.origin_requests) = (count, conns, requests);
        self
    }

    /// Pieces of one answer's body on their way at once, from 1 to
    /// [`WINDOW_MOST`]: each holds a chunk while it is fetched, read or
    /// sent, so that one answer cannot hold every chunk.
    #[must_use]
    pub const fn with_window(mut self, pieces: u32) -> CacheSizes {
        self.window = pieces;
        self
    }

    /// The cache is a shard of a cluster: a request for a key another
    /// shard owns is relayed to it, over a socket more each connection.
    #[must_use]
    pub const fn with_shards(mut self, shards: bool) -> CacheSizes {
        self.shards = shards;
        self
    }

    /// The most chunks one body of more than a block holds while it is
    /// relayed as it arrives: the one it is received into, and those of
    /// its pieces on their way to the origin. From
    /// [`STREAM_CHUNKS_MIN`] to [`STREAM_CHUNKS_MOST`]; a client sending
    /// faster than the origin takes waits once they are all in use.
    #[must_use]
    pub const fn with_stream_chunks(mut self, chunks: u32) -> CacheSizes {
        self.stream_chunks = chunks;
        self
    }

    /// How long a request's head may take to arrive whole, from when the
    /// cache began to read it: after the connection was accepted, or the
    /// answer before it was sent. Past it the connection is closed.
    #[must_use]
    pub const fn with_head_ns(mut self, ns: u64) -> CacheSizes {
        self.head_ns = ns;
        self
    }

    /// How long a send of an answer may wait for a completion. Past it
    /// the connection is closed, and what it held released.
    #[must_use]
    pub const fn with_answer_ns(mut self, ns: u64) -> CacheSizes {
        self.answer_ns = ns;
        self
    }

    /// Multipart uploads whose parts the cache keeps at once, and parts
    /// it keeps of each, at most 10,000: each part kept holds a memory
    /// chunk until its upload is completed, aborted or let go of. An
    /// upload past either bound is relayed, and not kept. None for a
    /// cache that keeps no upload.
    #[must_use]
    pub const fn with_uploads(mut self, uploads: u32, parts: u32) -> CacheSizes {
        (self.uploads, self.parts) = (uploads, parts);
        self
    }

    /// How long an upload whose parts the cache keeps may go without a
    /// part or its end before its parts are let go of.
    #[must_use]
    pub const fn with_upload_ns(mut self, ns: u64) -> CacheSizes {
        self.upload_ns = ns;
        self
    }

    /// How often the cache tells its origins' stores the time, and
    /// looks at its bounds, while it has anything in flight.
    #[must_use]
    pub const fn with_tick_ns(mut self, ns: u64) -> CacheSizes {
        self.tick_ns = ns;
        self
    }
}
