// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `longshore-cached`: the S3 cache of `longshore_cache` as a program.
//!
//! One thread a core, pinned if told to, each with its own backend
//! (`io_uring` on Linux, `kqueue` or `epoll` elsewhere or when told to be
//! portable), its own cache, its own slice of memory and of each drive,
//! and its own stores of the origins: a shard. The shards share nothing on
//! a request's path. With more than one core, or other nodes, each shard
//! owns the keys rendezvous hashing gives it and relays the others to
//! their owner; one thread more learns the cluster and publishes its map
//! to the node's shards.
//!
//! A stop, on `SIGTERM` or `SIGINT`, announces the node as leaving, waits
//! for the other nodes to hear it (`cached.leave_wait`), then stops every
//! shard: no new connection is taken, every answer under way is sent,
//! and, with `store.save`, the memory tier is saved to the disk tier, all
//! within `cached.stop_timeout`. A shard whose backend fails ends alone,
//! and the others serve on.
//!
//! What the program reads is one file: its own lines and the cache's
//! settings ([`program`]).

pub mod boot;
pub mod build;
pub mod node;
pub mod pem;
pub mod program;
pub mod refresh;
pub mod shard;
pub mod signals;
pub mod start;
