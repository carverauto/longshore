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
//! drive it. It does no I/O itself and never waits, so it shares one
//! backend and one thread with the files of its disk tier and the store of
//! its origin.
//!
//! The crate is built in the order of
//! `openspec/changes/add-s3-cache/tasks.md`. So far a cache holds nothing:
//! it listens, accepts, reads request heads and answers each request `503
//! SlowDown` in S3's form, which is what a cache that cannot serve answers
//! and what S3 clients retry. Its requirements are in the change's specs.
//!
//! [`store`] is the storage half, built next and not yet used by
//! [`Cache`]: what is known of each object, where each cached block is,
//! and a memory tier with eviction by a replaceable policy. [`fill`] is
//! the filling half, not yet used by [`Cache`] either: a block no tier
//! holds is fetched once, through the origin's store, into the chunk it
//! is served from.
//!
//! ```text
//! CacheConfig::plan(limits, sizes)      once: the Limits with the cache's share added
//! Cache::new(config, &limits)           once: every table of the cache
//! cache.listen(&mut io, addr)           once: listen and start accepting
//! io.tick(wait, &mut out)               collect
//! cache.on_completion(&mut io, c)       route: false means "not mine"
//! cache.poll(&mut io, io.now_ns())      submit what waited, see a stop
//! cache.next_event()                    pull events until None
//! ```
//!
//! # Panics
//!
//! Nothing a program calls on [`Cache`] panics, given a backend built from
//! the `Limits` its plan returned.

mod audit;
pub mod board;
mod cache;
mod config;
mod conn;
mod counts;
#[cfg(feature = "sim")]
mod digest;
mod event;
pub mod fill;
mod listen;
mod refusal;
mod serve;
mod sizes;
mod stop;
pub mod store;

pub use audit::Broken;
pub use cache::Cache;
pub use config::{CacheConfig, ConfigError, HEAD_MIN, HEAD_MOST};
pub use counts::Counts;
pub use event::Event;
pub use sizes::CacheSizes;
pub use stop::Stopper;

/// The I/O layer the cache runs on, from `longshore_common`: the backends,
/// [`Limits`], the buffer pools and completions. Re-exported, with the
/// names the cache's own calls take, so that a program using this crate
/// needs no other.
pub use longshore_common::io;
pub use longshore_common::io::{Completion, Completions, Io, Limits};
