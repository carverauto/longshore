// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The plan: a cache's share of the backend, and of its store's, its
//! fills' and its origins'.

use crate::answer::READ_OWN;
use crate::fill::FillSizes;
use crate::sizes::{FILLS_DEFAULT, TLS_BUFFER_DEFAULT, TLS_BUFFER_MIN, WINDOW_MOST};
use crate::store::StoreConfig;
use crate::CacheSizes;
use longshore_common::io::Limits;
use longshore_http_client::client::{ClientConfig, ClientConfigBuilder, HEAD_MAX_DEFAULT};

/// The smallest small buffer a cache takes: a request head worth reading
/// fits, and so does every answer the cache writes itself. A cache's
/// small buffers also hold the head of an answer to a read with every
/// line that describes its object: 512 bytes and as many as its store
/// keeps a path (`StoreSizes::with_headers_max`), 4 KiB unless set.
pub const HEAD_MIN: u32 = 1024;

/// The largest request head read, whatever the small buffers' size: what
/// the head parser's offsets hold.
pub const HEAD_MOST: u32 = 65_535;

/// Backend tokens a connection or the listener takes: its kind is the
/// token's place among them.
pub(crate) const TOKENS_EACH: u64 = 32;

/// The most parts S3 takes in an upload.
const PARTS_MOST: u32 = 10_000;

/// Backend tokens an origin's HTTP client takes for each connection.
const CLIENT_TOKENS_EACH: u64 = 8;

/// Why a plan, or a cache built on one, was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConfigError {
    /// No connection was asked for, or no time between ticks.
    Zero,
    /// The pool's small buffers are shorter than [`HEAD_MIN`], or than an
    /// answer with the most header lines the store keeps a path, the pool's
    /// block-aligned buffers are taken at a size that is not a store's
    /// block, or the pool would have more buffers than a `u32` names.
    ClassSize,
    /// The cache's tokens overflow, or a count of sockets or operations
    /// does.
    Tokens,
    /// A store's block is not a power of two from 64 KiB to 16 MiB, or
    /// not a multiple of the backend's block for direct I/O.
    Block,
    /// A store was asked to know no path, keys of no byte or of more
    /// than 1,024, or headers of more than 60 KiB a path.
    Paths,
    /// A store's disk tier has no drive, more drives than chunks, or no
    /// read or no write in flight at once.
    Disk,
    /// A store is to save its memory tier at a planned stop, and its
    /// disk tier keeps no log or has fewer chunks than the memory tier:
    /// there would not be room for all of it.
    Save,
    /// The window of an answer is none, or more than
    /// [`WINDOW_MOST`](crate::WINDOW_MOST) pieces.
    Window,
    /// More than 10,000 parts kept of an upload, more than `u32` holds of
    /// all, or no time for an upload to go without a part.
    Uploads,
    /// The origins are not as planned: an origin with no connection, or
    /// taking fewer operations than the fills may have at it; or, given
    /// to [`crate::Cache::new`], not as many as planned, one whose store
    /// receives bodies of another length than a block, or a bucket name
    /// that is not one or is given twice.
    Origins,
    /// TLS was asked for and cannot be had: the cache was built without
    /// the `tls` feature (nor `aws-lc`, `ring` or `rustls`), or a
    /// certificate was given to a cache not planned for TLS
    /// ([`crate::CacheSizes::with_tls`]).
    Tls,
}

/// A cache's share of the backend: what [`CacheConfig::plan`] added.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CacheConfig {
    pub(crate) sizes: CacheSizes,
    pub(crate) store: StoreConfig,
    pub(crate) fills: FillSizes,
    /// The listener's socket; the connections' follow it, then the
    /// origins'.
    pub(crate) sock_base: u32,
    /// Position of the first of the cache's small buffers in their class:
    /// connection `i` receives into `2 * i` and answers from `2 * i + 1`
    /// from there; the origins' heads follow.
    pub(crate) small_base: u32,
    pub(crate) head_max: u32,
    /// The first backend token of the origins' clients.
    pub(crate) origin_tokens: u64,
    /// Position of the first TLS buffer in the large class, connection
    /// `i` sealing into `2 * i` and opening from `2 * i + 1` from there;
    /// and their size, 0 for a cache that serves no TLS.
    pub(crate) tls_first: u32,
    pub(crate) tls_size: u32,
    /// The first of the sockets connection `i` relays to the owner of a
    /// key through, `hop_base + i`, for a shard of a cluster.
    pub(crate) hop_base: u32,
}

/// What the cache itself adds to `limits`: a socket for the listener and
/// one a connection, two small buffers a connection, and as many
/// operations as a connection and the listener can have in flight.
fn plan_own(limits: Limits, s: &CacheSizes) -> Result<Limits, ConfigError> {
    let add = |have: u32, more: u32| have.checked_add(more).ok_or(ConfigError::Tokens);
    let slots = add(s.conns, 1)?;
    let twice = s.conns.checked_mul(2).ok_or(ConfigError::Tokens)?;
    // A receive or a send of a head; the sends of a window's pieces,
    // each until its last completion; and a close.
    let each = add(s.window, 1)?;
    let ops = s.conns.checked_mul(each).ok_or(ConfigError::Tokens)?;
    // The listener's accept and close, and the cache's timer.
    let ops = add(ops, 3)?;
    Ok(limits
        .with_sockets_max(add(limits.sockets_max(), slots)?)
        .with_small_buffers(add(limits.small_buffers(), twice).map_err(|_| ConfigError::ClassSize)?)
        .with_ops_max(add(limits.ops_max(), ops)?))
}

/// What the origins' HTTP clients add to `limits`: a socket, a small
/// buffer for heads and three operations a connection, and one
/// operation more each, for a read of a credentials file.
fn plan_origins(limits: Limits, s: &CacheSizes) -> Result<Limits, ConfigError> {
    let add = |have: u32, more: u32| have.checked_add(more).ok_or(ConfigError::Tokens);
    let conns = u32::from(s.origins)
        .checked_mul(s.origin_conns)
        .ok_or(ConfigError::Tokens)?;
    let ops = conns.checked_mul(3).ok_or(ConfigError::Tokens)?;
    Ok(limits
        .with_sockets_max(add(limits.sockets_max(), conns)?)
        .with_small_buffers(add(limits.small_buffers(), conns).map_err(|_| ConfigError::ClassSize)?)
        .with_ops_max(add(add(limits.ops_max(), ops)?, u32::from(s.origins))?))
}

/// What TLS adds to `limits`, if `s` asks for it: two large buffers a
/// connection, the class taken at [`TLS_BUFFER_DEFAULT`] if nothing has
/// it. The `Limits`, the first TLS buffer's place in the class, and the
/// buffers' size.
fn plan_tls(limits: Limits, s: &CacheSizes) -> Result<(Limits, u32, u32), ConfigError> {
    if !s.tls {
        return Ok((limits, 0, 0));
    }
    if !cfg!(feature = "tls-core") {
        return Err(ConfigError::Tls);
    }
    let first = limits.buffers();
    let free = first == 0 && limits.buffer_size() < TLS_BUFFER_MIN;
    let size = if free {
        TLS_BUFFER_DEFAULT
    } else {
        limits.buffer_size()
    };
    if size < TLS_BUFFER_MIN {
        return Err(ConfigError::ClassSize);
    }
    let more = s.conns.checked_mul(2).ok_or(ConfigError::ClassSize)?;
    let count = first.checked_add(more).ok_or(ConfigError::ClassSize)?;
    let out = limits.with_buffers(count).with_buffer_size(size);
    Ok((out, first, size))
}

impl CacheConfig {
    /// `limits` with room for a cache of `sizes`, its store, and the
    /// HTTP clients of its origins' stores, and the cache's share. Build
    /// the backend from the returned `Limits`, or from `Limits` planned
    /// further on top of them, and give those to [`crate::Cache::new`].
    ///
    /// The cache takes a socket for its listener and one a connection,
    /// two small buffers a connection, and an operation a connection for
    /// each piece of its window and one more, and three for the
    /// listener. The store plans its chunks and its disk tier
    /// ([`StoreConfig::plan`]). Each origin's client takes a socket, a
    /// small buffer and three operations a connection, and one more
    /// operation. A cache that serves TLS takes two large buffers a
    /// connection ([`CacheSizes::with_tls`]), and no more operations:
    /// a connection's stream has one send or one receive in flight.
    pub fn plan(limits: Limits, sizes: CacheSizes) -> Result<(Limits, CacheConfig), ConfigError> {
        let s = sizes;
        if s.conns == 0 || s.tick_ns == 0 {
            return Err(ConfigError::Zero);
        }
        if s.window == 0 || s.window > WINDOW_MOST {
            return Err(ConfigError::Window);
        }
        let parts = s.uploads.checked_mul(s.parts);
        if s.parts > PARTS_MOST || parts.is_none() || s.upload_ns == 0 {
            return Err(ConfigError::Uploads);
        }
        let size = limits.small_buffer_size();
        if size < HEAD_MIN {
            return Err(ConfigError::ClassSize);
        }
        // An answer to a read carries every line that describes its
        // object, as many as the store keeps a path, beside its own.
        let room = size.min(HEAD_MOST) - READ_OWN;
        let mut s = s;
        if !s.store.heads_set {
            s.store.heads_max = s.store.heads_max.min(room);
        } else if s.store.heads_max > room {
            return Err(ConfigError::ClassSize);
        }
        let own_tokens = (u64::from(s.conns) + 1) * TOKENS_EACH;
        let store_base = s
            .token_base
            .checked_add(own_tokens)
            .ok_or(ConfigError::Tokens)?;
        let own = plan_own(limits, &s)?;
        let (stored, store) = StoreConfig::plan(own, s.store.with_token_base(store_base))?;
        let fills = fills_of(&s, &store);
        let short = s.origin_conns == 0
            || s.origin_conns > u32::MAX / 3
            || s.origin_requests < fills.requests();
        if s.origins > 0 && short {
            return Err(ConfigError::Origins);
        }
        let origins = plan_origins(stored, &s)?;
        let (out, tls_first, tls_size) = plan_tls(origins, &s)?;
        // A shard's relays to owners: a socket and an operation more each
        // connection; and its Unix-domain listener and its listener on the
        // node's shared port, behind them, with an accept and a close each.
        let hop_base = out.sockets_max();
        let out = if s.shards {
            let add = |a: u32, b: u32| a.checked_add(b).ok_or(ConfigError::Tokens);
            out.with_sockets_max(add(add(hop_base, s.conns)?, 2)?)
                .with_ops_max(add(add(out.ops_max(), s.conns)?, 4)?)
        } else {
            out
        };
        if !buffers_fit(&out) {
            return Err(ConfigError::ClassSize);
        }
        let origin_tokens = store_base
            .checked_add(store.tokens())
            .ok_or(ConfigError::Tokens)?;
        let config = CacheConfig {
            sizes: s,
            store,
            fills,
            sock_base: limits.sockets_max(),
            small_base: limits.small_buffers(),
            head_max: size.min(HEAD_MOST),
            origin_tokens,
            tls_first,
            tls_size,
            hop_base,
        };
        let _: u64 = origin_tokens
            .checked_add(config.origin_client_tokens())
            .ok_or(ConfigError::Tokens)?;
        Ok((out, config))
    }

    /// The first backend token of the cache.
    #[must_use]
    pub const fn token_base(&self) -> u64 {
        self.sizes.token_base
    }

    /// How many backend tokens the cache uses, from
    /// [`CacheConfig::token_base`]: its own, its store's disk tier's,
    /// and its origins' HTTP clients'. Route a completion with a token
    /// in that range to [`crate::Cache::on_completion`]; it takes those
    /// of an origin's name resolution or credentials file too.
    #[must_use]
    pub fn tokens(&self) -> u64 {
        self.own_tokens() + self.store.tokens() + self.origin_client_tokens()
    }

    /// The cache's own tokens: those of its connections and listener.
    pub(crate) const fn own_tokens(&self) -> u64 {
        (self.sizes.conns as u64 + 1) * TOKENS_EACH
    }

    /// The tokens of the origins' clients, all of them.
    fn origin_client_tokens(&self) -> u64 {
        u64::from(self.sizes.origins) * u64::from(self.sizes.origin_conns) * CLIENT_TOKENS_EACH
    }

    /// Connections at once.
    #[must_use]
    pub const fn conns(&self) -> u32 {
        self.sizes.conns
    }

    /// Whether the cache is planned to serve TLS.
    #[must_use]
    pub const fn tls(&self) -> bool {
        self.tls_size > 0
    }

    /// The longest request head the cache reads, in bytes.
    #[must_use]
    pub const fn head_max(&self) -> u32 {
        self.head_max
    }

    /// Bytes of each connection's room for the header lines of an answer
    /// from the origin it passes on: what its answer buffer holds beside
    /// the fields of the cache's own.
    pub(crate) const fn heads_room(&self) -> u32 {
        self.head_max.saturating_sub(READ_OWN)
    }

    /// The store's share.
    #[must_use]
    pub const fn store(&self) -> StoreConfig {
        self.store
    }

    /// What the fills are planned with.
    #[must_use]
    pub const fn fills(&self) -> FillSizes {
        self.fills
    }

    /// Origins the cache is planned for.
    #[must_use]
    pub const fn origins(&self) -> u16 {
        self.sizes.origins
    }

    /// Calls relayed to each origin at once: the operations its store
    /// takes past those the fills may have at it.
    pub(crate) fn relays(&self) -> u32 {
        self.sizes
            .origin_requests
            .saturating_sub(self.fills.requests())
    }

    /// The operations the store of each origin is to take at once:
    /// give it to `longshore_s3::s3::Config::with_requests_max`.
    #[must_use]
    pub const fn origin_requests(&self) -> u32 {
        self.sizes.origin_requests
    }

    /// The HTTP client of origin `n`, on a backend built from `limits`,
    /// as far as the plan says it: its connections, its first socket, its
    /// first head buffer, its first token, a body of one block, and a
    /// head as long as a small buffer holds, up to the client's default.
    /// Set the rest, build it, and make origin `n`'s
    /// `longshore_s3::s3::Config` with it. `None` past the origins.
    #[must_use]
    pub fn origin_client(&self, limits: &Limits, n: u16) -> Option<ClientConfigBuilder> {
        if n >= self.sizes.origins {
            return None;
        }
        let (conns, each) = (self.sizes.conns, self.sizes.origin_conns);
        let before = u32::from(n) * each;
        let sock = self.sock_base + 1 + conns + before;
        let head = limits.small(self.small_base + 2 * conns + before).get();
        let tokens = self.origin_tokens + u64::from(before) * CLIENT_TOKENS_EACH;
        let block = self.store.block();
        let head_max = limits.small_buffer_size().min(HEAD_MAX_DEFAULT);
        Some(ClientConfig::builder(each, sock, head, block, tokens).head_max(head_max))
    }
}

/// The fills of `s`: as given, or the plan's own; either way of keys as
/// long as the store's.
fn fills_of(s: &CacheSizes, store: &StoreConfig) -> FillSizes {
    let waiting = s.conns.saturating_mul(s.window);
    let mut fills = s.fills.unwrap_or(
        FillSizes::new(FILLS_DEFAULT, waiting)
            .with_room(FILLS_DEFAULT)
            .with_races(2),
    );
    fills.key_max = store.sizes.key_max;
    fills
}

/// Whether every buffer of `l` can be named by a `u32`, as `Limits`
/// requires.
pub(crate) fn buffers_fit(l: &Limits) -> bool {
    l.buffers()
        .checked_add(l.small_buffers())
        .and_then(|n| n.checked_add(l.aligned_buffers()))
        .and_then(|n| n.checked_add(l.ring_buffers()))
        .and_then(|n| n.checked_add(l.area_pages()))
        .is_some()
}
