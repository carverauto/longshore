// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A cache for S3 over `Io`: one set a core, driven from the caller's loop,
//! on io_uring, the portable backend and the simulator.
//!
//! A [`Cache`] is planned and driven like `longshore_tcp`'s `Net` and
//! `longshore_file`'s `Files`: [`CacheConfig::plan`] adds its share to
//! `Limits`, [`Cache::new`] makes every table, and
//! [`Cache::on_completion`], [`Cache::poll`] and [`Cache::next_event`]
//! drive it. It owns its store, its fills and the S3 stores of its
//! origins, and drives them all on the one backend and the one thread.
//! It does no I/O but through `Io`, and never waits.
//!
//! The crate is built in the order of
//! `openspec/changes/archive/2026-12-04-add-s3-cache/tasks.md`; its requirements are in
//! the `cache-*` specs of `openspec/specs/`. A cache serves GET and HEAD of objects of its
//! origins, whole or a range, with their conditions, from its memory
//! tier with zero-copy sends straight from the chunks, from its disk
//! tier through one read into a chunk, and from the origin by one fetch
//! a block, which every request for the block waits for. It relays PUT,
//! DELETE, copy, the multipart calls and listing to the origin with its
//! own credentials, answers each as the origin answered, and keeps what
//! the origin acknowledged: a body as the new version's block, in the
//! chunk it was received into, and the ETag and size of each object a
//! listing names. It verifies each request with its own key table.
//! Other calls, on a bucket or on an object's other resources, are sent on
//! to the origin as they came and answered as it answered. A cache that
//! cannot serve answers `503 SlowDown` in S3's form, which S3 clients
//! retry.
//!
//! What it holds is kept true to the origin by the mode of each prefix
//! ([`modes`], [`Cache::with_modes`]): `immutable`, `through`, `ttl` or
//! `validate`. A key under no prefix of the table is relayed without
//! caching: read from the origin through chunks let go of once sent,
//! nothing of it kept. A cache given no table keeps every key under
//! `immutable`. In every mode a write relayed through the cache and the
//! reads of its key meet at the cache: a read that comes while the write
//! is at the origin is relayed without caching, and the path is
//! forgotten, or learned at the version written, before the write is
//! answered. A client that wrote a key around the cache says so with a
//! notice, `POST /<bucket>/<key>?x-longshore-notice` signed with a write
//! grant of the key, which forgets the path and is answered `204`.
//!
//! It serves plain HTTP, and TLS 1.3 when built with the `tls` feature
//! and given a certificate ([`CacheSizes::with_tls`], `Cache::with_tls`).
//! Over TLS a body is sealed from its chunk into the connection's TLS
//! send buffer and sent from there: that is the one copy on the serving
//! path, which in the clear sends every body zero-copy from its chunk.
//! The fast path is plain HTTP on a network that encrypts below it.
//!
//! [`store`] is the storage half: what is known of each object, where
//! each cached block is, and a memory tier with eviction by a replaceable
//! policy. [`fill`] is the filling half: a block no tier holds is fetched
//! once, through the origin's store, into the chunk it is served from.
//! [`keys`] holds the cache's access keys.
//!
//! ```text
//! CacheConfig::plan(limits, sizes)           once: the Limits with the cache's share added
//! config.origin_client(&limits, n)           once each: origin n's HTTP client, as planned
//! Cache::new(config, &limits, origins)       once: every table of the cache
//!     .with_keys(keys)                       verify requests with this key table
//!     .with_modes(modes)                     keep each prefix under its mode
//!     .with_tls(setup)?                      serve TLS, if planned with it
//! cache.open_disk(&mut io, &files)           once, with a disk tier
//! cache.listen(&mut io, addr)                once: listen and start accepting
//! io.tick(wait, &mut out)                    collect
//! cache.on_completion(&mut io, c)            route: false means "not mine"
//! cache.poll(&mut io, io.now_ns())           drive everything once a turn
//! cache.next_event()                         pull events until None
//! ```
//!
//! # Panics
//!
//! Nothing a program calls on [`Cache`] panics, given a backend built from
//! the `Limits` its plan returned.

mod access;
mod answer;
mod audit;
pub mod board;
mod body;
mod bounds;
mod cache;
mod carry;
pub mod check;
mod cluster_calls;
mod conditions;
mod config;
mod conn;
mod consistency;
mod counts;
#[cfg(feature = "sim")]
mod digest;
mod event;
pub mod fill;
mod forget;
mod heads;
mod hop;
mod keep;
pub mod keys;
mod listen;
pub mod membership;
pub mod modes;
mod origin;
mod pass;
mod range;
mod read;
pub mod refresher;
mod refusal;
mod relay;
mod relayed;
mod reply;
mod request;
mod said;
#[cfg(feature = "tls-core")]
mod secure;
mod serve;
pub mod settings;
mod sizes;
mod stop;
pub mod store;
mod stream;
mod uploads;
mod wait;
mod write;

pub use audit::Broken;
pub use cache::Cache;
pub use config::{CacheConfig, ConfigError, HEAD_MIN, HEAD_MOST};
pub use counts::Counts;
pub use event::Event;
pub use origin::Origin;
pub use sizes::{
    CacheSizes, ANSWER_NS_DEFAULT, FILLS_DEFAULT, HEAD_NS_DEFAULT, PARTS_DEFAULT,
    STREAM_CHUNKS_DEFAULT, STREAM_CHUNKS_MIN, STREAM_CHUNKS_MOST, TICK_NS_DEFAULT,
    TLS_BUFFER_DEFAULT, TLS_BUFFER_MIN, UPLOADS_DEFAULT, UPLOAD_NS_DEFAULT, WINDOW_DEFAULT,
    WINDOW_MOST,
};
pub use stop::Stopper;

/// The I/O layer the cache runs on, from `longshore_common`: the backends,
/// [`Limits`], the buffer pools and completions. Re-exported, with the
/// names the cache's own calls take, so that a program using this crate
/// needs no other.
pub use longshore_common::io;
pub use longshore_common::io::{Completion, Completions, Io, Limits};
/// The certificate and key a cache serves TLS with
/// ([`Cache::with_tls`]), from `longshore_tls`. Only with the `tls`
/// feature.
#[cfg(feature = "tls-core")]
pub use longshore_tls::handshake::ServerSetup;
