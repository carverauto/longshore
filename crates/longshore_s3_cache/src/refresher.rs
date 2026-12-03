// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Learning the shards of the cluster.
//!
//! The nodes are a list of addresses, or the addresses a DNS name resolves
//! to (a Kubernetes headless service): resolved with `longshore_dns` on
//! the refresher's own schedule, whatever the records' lifetimes say. On
//! each round, every node is asked for its shards
//! (`GET /?x-longshore-shards`), a few at a time; a node that does not
//! answer within the round's bound is left out of the map until it does,
//! so that a node not ready is never sent to. The node the refresher runs
//! on is in the map as it says it is, unasked. The map the round learned
//! is published to the node's cores ([`Membership`]); a name that does
//! not resolve keeps the last map in use.
//!
//! A refresher is driven like a cache, on the backend of the core it runs
//! on: [`Refresher::on_completion`] for each completion it owns,
//! [`Refresher::poll`] on each turn of the loop.

use crate::membership::Membership;
use longshore_common::io::{BufId, Completion, Io, Limits, Sock};
use longshore_dns::resolver::{Config as ResolverConfig, Resolver};
use longshore_http_client::client::{Client, ClientConfig, Done, Handled, Request};
use longshore_s3::shards::{Node, Shards, NODES_MOST};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

/// Nodes asked at once, unless set.
pub const ASKS_DEFAULT: u32 = 4;
/// How often the nodes are asked, unless set: every five seconds.
pub const EVERY_NS_DEFAULT: u64 = 5_000_000_000;
/// How long a round may take, unless set: a second; a node that has not
/// answered by then is left out.
pub const ROUND_NS_DEFAULT: u64 = 1_000_000_000;
/// The most bytes of a node's answer.
const ANSWER_MOST: u32 = 4096;

/// Where the nodes are found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// These addresses, each a node's shared port.
    Nodes(Vec<SocketAddr>),
    /// The addresses `host` resolves to, asked of `servers`, each on
    /// `port`.
    Name {
        /// The name.
        host: String,
        /// The shared port of each node.
        port: u16,
        /// The nameservers asked.
        servers: Vec<SocketAddr>,
    },
}

/// What a refresher is planned with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefresherSizes {
    pub(crate) source: Source,
    pub(crate) asks: u32,
    pub(crate) every_ns: u64,
    pub(crate) round_ns: u64,
    pub(crate) token_base: u64,
}

impl RefresherSizes {
    /// A refresher of the nodes `source` names, its tokens from
    /// `token_base`.
    #[must_use]
    pub const fn new(source: Source, token_base: u64) -> RefresherSizes {
        RefresherSizes {
            source,
            asks: ASKS_DEFAULT,
            every_ns: EVERY_NS_DEFAULT,
            round_ns: ROUND_NS_DEFAULT,
            token_base,
        }
    }

    /// Nodes asked at once.
    #[must_use]
    pub const fn with_asks(mut self, asks: u32) -> RefresherSizes {
        self.asks = asks;
        self
    }

    /// How often the nodes are asked, and how long a round may take.
    #[must_use]
    pub const fn with_times(mut self, every_ns: u64, round_ns: u64) -> RefresherSizes {
        (self.every_ns, self.round_ns) = (every_ns, round_ns);
        self
    }
}

/// Why a refresher cannot be planned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefresherError {
    /// No node to ask, more than a map holds, no ask at once, or a time
    /// of zero.
    Sizes,
    /// The backend has no room for it.
    Limits,
    /// The name cannot be resolved as given.
    Resolver(longshore_dns::ConfigError),
}

/// A refresher's share of the backend.
#[derive(Clone, Debug)]
pub struct RefresherConfig {
    sizes: RefresherSizes,
    client: ClientConfig,
    /// The first of its small buffers: a head and an answer each ask,
    /// then the resolver's.
    small: u32,
    /// The first of its sockets: one each ask, then the resolver's.
    sock: u32,
}

impl RefresherConfig {
    /// The share of a backend of `limits` a refresher of `sizes` takes:
    /// the `Limits` with it added, and its configuration.
    pub fn plan(
        limits: Limits,
        sizes: RefresherSizes,
    ) -> Result<(Limits, RefresherConfig), RefresherError> {
        let nodes = match &sizes.source {
            Source::Nodes(nodes) => nodes.len(),
            Source::Name { servers, .. } => servers.len().max(1),
        };
        if nodes == 0 || nodes > NODES_MOST || sizes.asks == 0 || sizes.every_ns == 0 {
            return Err(RefresherError::Sizes);
        }
        if sizes.round_ns == 0 || limits.small_buffer_size() < ANSWER_MOST {
            return Err(RefresherError::Sizes);
        }
        let dns = match &sizes.source {
            Source::Nodes(_) => 0,
            Source::Name { servers, .. } => servers.len() as u32,
        };
        let (sock, small) = (limits.sockets_max(), limits.small_buffers());
        let asks = sizes.asks;
        let add = |a: u32, b: u32| a.checked_add(b).ok_or(RefresherError::Limits);
        // A head and an answer each ask; a receive each nameserver, and
        // one to send from.
        let buffers = add(2 * asks, if dns > 0 { dns + 1 } else { 0 })?;
        let planned = limits
            .with_sockets_max(add(sock, asks + dns)?)
            .with_small_buffers(add(small, buffers)?);
        let head = planned.small(small).get();
        // An ask lasts a round at most: a node that does not answer, its
        // connect lost, must not hold a connection the next round needs.
        let client = ClientConfig::builder(asks, sock, head, ANSWER_MOST, sizes.token_base)
            .head_max(ANSWER_MOST)
            .request_timeout_ns(sizes.round_ns)
            .build()
            .map_err(|_| RefresherError::Limits)?;
        let ops = Client::ops_in_flight_max(&client) + 2 * dns;
        let planned = planned.with_ops_max(add(limits.ops_max(), ops)?);
        let config = RefresherConfig {
            sizes,
            client,
            small,
            sock,
        };
        Ok((planned, config))
    }

    /// The tokens it uses: from the base it was given, this many.
    #[must_use]
    pub fn tokens(&self) -> u64 {
        u64::from(self.sizes.asks) * 8 + 16
    }
}

/// A node asked in the round under way.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Asked {
    /// Not yet asked.
    Due(SocketAddr),
    /// Asked by the request of this token.
    Out(SocketAddr, u64),
    /// Answered, or given up on.
    Done,
}

/// Learns the shards of the cluster. See the [module](self).
pub struct Refresher {
    cfg: RefresherConfig,
    client: Client,
    resolver: Option<Resolver>,
    membership: Arc<Membership>,
    own: Node,
    /// The buffer each ask's answer lands in.
    answers: Box<[BufId]>,
    /// When the next round is due, and when the round under way ends.
    next_ns: u64,
    ends_ns: Option<u64>,
    asked: [Option<Asked>; NODES_MOST],
    learned: Shards,
    /// The last map the rounds learned, kept while a name does not
    /// resolve.
    last: Option<Shards>,
    tokens: u64,
}

impl Refresher {
    /// A refresher planned by `cfg` on a backend of `limits`, learning the
    /// shards of the nodes besides `own`, the node it runs on, and
    /// publishing them to `membership`.
    pub fn new(
        cfg: RefresherConfig,
        limits: &Limits,
        own: Node,
        membership: Arc<Membership>,
    ) -> Result<Refresher, RefresherError> {
        let client = Client::new(cfg.client);
        let resolver = match &cfg.sizes.source {
            Source::Nodes(_) => None,
            Source::Name { host, servers, .. } => {
                let dns = servers.len() as u32;
                let base = cfg.client.token_base() + u64::from(cfg.sizes.asks) * 8;
                let rx = |k: u32| limits.small(cfg.small + 2 * cfg.sizes.asks + k.min(dns - 1));
                let socks = [
                    Sock::new(cfg.sock + cfg.sizes.asks),
                    Sock::new(cfg.sock + cfg.sizes.asks + (dns - 1).min(1)),
                ];
                let config = ResolverConfig::new(
                    servers.clone(),
                    vec![host.clone()],
                    socks,
                    [rx(0), rx(1)],
                    limits.small(cfg.small + 2 * cfg.sizes.asks + dns),
                    base,
                )
                .with_refresh_ns(cfg.sizes.every_ns);
                Some(Resolver::new(config).map_err(RefresherError::Resolver)?)
            }
        };
        let tokens = cfg.client.token_base();
        let asks = cfg.sizes.asks;
        let answers = (0..asks)
            .map(|k| limits.small(cfg.small + asks + k))
            .collect();
        Ok(Refresher {
            cfg,
            client,
            resolver,
            membership,
            own,
            answers,
            next_ns: 0,
            ends_ns: None,
            asked: [None; NODES_MOST],
            learned: Shards::new(),
            last: None,
            tokens,
        })
    }

    /// Begin: resolve the name, if the nodes are one.
    pub fn start<IO: Io>(&mut self, io: &mut IO) {
        if let Some(resolver) = self.resolver.as_mut() {
            resolver.start(io);
        }
    }

    /// Take the completion `c`, if it is the refresher's: whether it was.
    pub fn on_completion<IO: Io>(&mut self, io: &mut IO, c: Completion) -> bool {
        if let Some(resolver) = self.resolver.as_mut() {
            if resolver.on_completion(io, c) {
                return true;
            }
        }
        match self.client.on_completion(io, c) {
            Handled::NotMine => false,
            Handled::Pending => true,
            Handled::Done(done) => {
                self.answered(io, &done);
                true
            }
        }
    }

    /// Start a round if one is due, ask the nodes not yet asked, and
    /// publish what a round learned once it is over.
    pub fn poll<IO: Io>(&mut self, io: &mut IO) {
        let now = io.now_ns();
        self.client.tick(io);
        if self.ends_ns.is_none() && now >= self.next_ns {
            self.begin(now);
        }
        self.ask(io);
        let over = self.asked.iter().flatten().all(|a| *a == Asked::Done);
        if self.ends_ns.is_some_and(|end| over || now >= end) {
            self.end(io, now);
        }
    }

    /// Start a round: the nodes to ask, as listed or as the name resolves.
    fn begin(&mut self, now: u64) {
        self.asked = [None; NODES_MOST];
        let mut k = 0;
        let mut due = |addr: SocketAddr| {
            if k < NODES_MOST {
                self.asked[k] = Some(Asked::Due(addr));
                k += 1;
            }
        };
        match (&self.cfg.sizes.source, self.resolver.as_ref()) {
            (Source::Nodes(nodes), _) => nodes.iter().copied().for_each(&mut due),
            (Source::Name { port, .. }, Some(resolver)) => {
                if !resolver.ready() {
                    // Nothing resolved yet: try again shortly.
                    self.next_ns = now + self.cfg.sizes.round_ns;
                    return;
                }
                // The one name it resolves.
                for ip in resolver.addrs(0) {
                    due(SocketAddr::new(*ip, *port));
                }
            }
            (Source::Name { .. }, None) => {}
        }
        // The node itself, as it says it is.
        self.learned = Shards::new().with(self.own).unwrap_or_default();
        self.ends_ns = Some(now + self.cfg.sizes.round_ns);
    }

    /// Ask the nodes due, as many as there is room for.
    fn ask<IO: Io>(&mut self, io: &mut IO) {
        for k in 0..NODES_MOST {
            let Some(Asked::Due(addr)) = self.asked[k] else {
                continue;
            };
            let token = self.tokens;
            let answer = self.answer_of(token);
            let mut room = [0u8; 64];
            let host = addr_host(addr, &mut room);
            // Each node its own connections: the pool reuses one by host.
            let id = longshore_s3::shards::host_id(addr);
            let req = Request::new("GET", "/?x-longshore-shards", host, id, addr)
                .with_response_buf(Some(answer));
            if self.client.start(io, token, &req).is_err() {
                return;
            }
            self.tokens += 1;
            self.asked[k] = Some(Asked::Out(addr, token));
        }
    }

    /// The request of `done` ended: what its node said of its shards
    /// joins the round's map.
    fn answered<IO: Io>(&mut self, io: &mut IO, done: &Done) {
        let Some(k) = self
            .asked
            .iter()
            .position(|a| matches!(a, Some(Asked::Out(_, token)) if *token == done.token()))
        else {
            return;
        };
        let Some(Asked::Out(addr, _)) = self.asked[k] else {
            return;
        };
        self.asked[k] = Some(Asked::Done);
        let Ok(response) = done.result() else {
            return;
        };
        if response.status() != 200 {
            return;
        }
        let answer = self.answer_of(done.token());
        let text = &io.buf(answer)[..response.body_len() as usize];
        let Some(told) = Shards::read(text, Some(addr.ip())) else {
            return;
        };
        for node in told.nodes() {
            if let Some(map) = self.learned.with(*node) {
                self.learned = map;
            }
        }
    }

    /// The round is over: publish what it learned.
    fn end<IO: Io>(&mut self, io: &mut IO, now: u64) {
        // What was asked and not answered within the round is let go of:
        // its connection is the next round's.
        for k in 0..NODES_MOST {
            if let Some(Asked::Out(_, token)) = self.asked[k] {
                let _: Handled = self.client.cancel(io, token);
                self.asked[k] = Some(Asked::Done);
            }
        }
        self.ends_ns = None;
        self.next_ns = now + self.cfg.sizes.every_ns;
        let _: bool = self.membership.publish(&self.learned);
        self.last = Some(self.learned);
    }

    /// The buffer the answer to the ask of `token` lands in: one each of
    /// the asks at once, taken in turn.
    fn answer_of(&self, token: u64) -> BufId {
        let asks = self.answers.len() as u64;
        self.answers[((token - self.cfg.client.token_base()) % asks) as usize]
    }

    /// The node the refresher runs on, as it says it is: leaving, once
    /// told so, at the next round.
    pub fn set_leaving(&mut self, leaving: bool) {
        self.own = self.own.leaving(leaving);
        let map = self.last.unwrap_or_default();
        if let Some(map) = map.with(self.own) {
            let _: bool = self.membership.publish(&map);
            self.last = Some(map);
        }
    }
}

/// `addr` as a `Host` value, written into `room`.
fn addr_host(addr: SocketAddr, room: &mut [u8; 64]) -> &str {
    use std::io::Write;
    let mut cursor = std::io::Cursor::new(&mut room[..]);
    let written = match addr.ip() {
        IpAddr::V4(ip) => write!(cursor, "{ip}:{}", addr.port()),
        IpAddr::V6(ip) => write!(cursor, "[{ip}]:{}", addr.port()),
    };
    // 64 bytes hold any address and port as text.
    let len = written.map_or(0, |()| cursor.position() as usize);
    core::str::from_utf8(&room[..len]).unwrap_or_default()
}

#[cfg(test)]
#[path = "refresher_tests.rs"]
mod tests;
