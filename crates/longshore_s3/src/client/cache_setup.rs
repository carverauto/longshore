// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a client is told of a cache it reads and writes through
//! ([`super::Builder::cache`]).

use crate::creds::Credentials;
use std::net::SocketAddr;

/// A cache's nodes, its bucket, the credentials it verifies the client
/// with, and how long the client waits for it.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct CacheSetup {
    /// Nodes of the cache, each a port they share.
    pub nodes: Vec<SocketAddr>,
    /// Or a name whose records are the nodes, and their shared port.
    pub name: Option<(String, u16)>,
    /// The bucket, as the cache names it.
    pub bucket: String,
    /// The region the cache verifies requests for.
    pub region: String,
    /// The keys of the cache's key table the client signs with.
    pub credentials: Credentials,
    /// How long a read waits for its shard before it goes to the origin.
    pub deadline_ns: u64,
    /// How often the map is asked for.
    pub every_ns: u64,
}

impl CacheSetup {
    /// The cache whose nodes are `nodes`, serving `bucket`, signed for in
    /// `region` with `credentials`: a read waits 200 ms for its shard,
    /// and the map is asked for every 5 s.
    #[must_use]
    pub fn new(
        nodes: &[SocketAddr],
        bucket: &str,
        region: &str,
        credentials: Credentials,
    ) -> CacheSetup {
        CacheSetup {
            nodes: nodes.to_vec(),
            name: None,
            bucket: bucket.to_string(),
            region: region.to_string(),
            credentials,
            deadline_ns: 200_000_000,
            every_ns: 5_000_000_000,
        }
    }

    /// The nodes are the addresses `host` resolves to, each on `port`
    /// (a Kubernetes headless service), rather than a list.
    #[must_use]
    pub fn with_name(mut self, host: &str, port: u16) -> CacheSetup {
        self.name = Some((host.to_string(), port));
        self
    }

    /// How long a read waits for its shard.
    #[must_use]
    pub const fn with_deadline_ns(mut self, ns: u64) -> CacheSetup {
        self.deadline_ns = ns;
        self
    }

    /// How often the map is asked for.
    #[must_use]
    pub const fn with_every_ns(mut self, ns: u64) -> CacheSetup {
        self.every_ns = ns;
        self
    }
}
