// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The thread of a client built with a cache that learns the cache's map:
//! every `every`, it asks a node of the cache for the whole map
//! (`GET /?x-longshore-membership`, signed with the cache credentials as
//! any request), the nodes in turn until one answers, and publishes what
//! it answered to the lanes' [`Membership`]. The nodes are a list, or the
//! addresses a name resolves to, on this thread's own schedule whatever
//! the records' lifetimes say.

use super::run::Backend;
use crate::client::CacheSetup;
use crate::membership::Membership;
use crate::options::Options;
use crate::report::{End, Limit};
use crate::s3::{Config, Endpoint, Forward, Method, Outcome, Vendor, S3};
use crate::shards::Shards;
use longshore_common::io::{BufId, Completions, Limits, Op, Sock, Token};
use longshore_dns::Resolver;
use longshore_http_client::client::ClientConfig;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};

const MS: u64 = 1_000_000;
const TIMER: u64 = 1 << 50;
/// The answer buffer: the longest map told.
const ANSWER: u32 = crate::shards::TEXT_MOST as u32;

/// The thread's backend, store and resolver, and where it is.
struct Learner<'a, B> {
    setup: &'a CacheSetup,
    io: B,
    s3: S3,
    resolver: Option<Resolver>,
    /// The shared port, for a name's addresses.
    port: u16,
    /// Nodes asked so far; the one asked now; whether a round is due.
    next: usize,
    asking: Option<SocketAddr>,
    due: bool,
}

/// Learn the map of the cache `setup` names into `membership` until
/// `stop`. Why it could not start, if it could not.
pub(super) fn run<B: Backend>(
    setup: &CacheSetup,
    nameservers: &[SocketAddr],
    membership: &Membership,
    stop: &AtomicBool,
) -> Result<(), String> {
    let mut l = Learner::<B>::build(setup, nameservers)?;
    let tick = Op::Timeout {
        nanos: setup.every_ns,
    };
    l.io.submit(Token::new(TIMER), tick)
        .map_err(|_| "the cache's map: its timer".to_string())?;
    let mut out = Completions::new(16);
    while !stop.load(Ordering::Acquire) {
        l.ask();
        l.io.tick(true, &mut out)
            .map_err(|e| format!("the cache's map: {e}"))?;
        while let Some(c) = out.pop() {
            if c.token().get() == TIMER {
                l.s3.tick(&mut l.io);
                l.due = true;
                l.io.submit(Token::new(TIMER), tick)
                    .map_err(|_| "the cache's map: its timer".to_string())?;
            } else if !l
                .resolver
                .as_mut()
                .is_some_and(|r| r.on_completion(&mut l.io, c))
            {
                let _: bool = l.s3.on_completion(&mut l.io, c);
            }
        }
        l.heard(membership);
    }
    Ok(())
}

impl<'a, B: Backend> Learner<'a, B> {
    fn build(setup: &'a CacheSetup, nameservers: &[SocketAddr]) -> Result<Self, String> {
        let limits = Limits::BASE
            .with_sockets_max(1 + 2)
            .with_buffers(1)
            .with_buffer_size(ANSWER.next_multiple_of(4096))
            .with_small_buffers(1 + 3)
            .with_small_buffer_size(8192)
            .with_ops_max(16);
        let mut io = B::build(limits).map_err(|e| format!("the cache's map: {e}"))?;
        let http =
            ClientConfig::builder(1, 0, limits.small(0).get(), limits.buffer_size(), 1 << 40)
                .request_timeout_ns(setup.deadline_ns.max(100 * MS) * 4)
                .build()
                .map_err(|e| format!("the cache's map: {e:?}"))?;
        // The name's addresses, resolved here, each asked in turn as a
        // listed node is.
        let mut resolver = match &setup.name {
            Some((host, _)) => {
                let config = longshore_dns::Config::new(
                    nameservers.to_vec(),
                    vec![host.clone()],
                    [Sock::new(1), Sock::new(2)],
                    [limits.small(1), limits.small(2)],
                    limits.small(3),
                    3 << 40,
                )
                .with_refresh_ns(setup.every_ns);
                Some(Resolver::new(config).map_err(|e| format!("{host}: {e:?}"))?)
            }
            None => None,
        };
        if let Some(r) = resolver.as_mut() {
            r.start(&mut io);
        }
        let port = setup.name.as_ref().map_or(0, |(_, port)| *port);
        let any = SocketAddr::from(([127, 0, 0, 1], port));
        let endpoint = Endpoint::Fixed(setup.nodes.first().copied().unwrap_or(any));
        let config = Config::new(
            Vendor::S3,
            "cache".into(),
            setup.region.clone(),
            setup.credentials,
            http,
            endpoint,
        )
        .with_port(port)
        .with_requests_max(1)
        .with_attempts_max(1);
        let mut s3 = S3::new(config);
        s3.start(&mut io);
        Ok(Learner {
            setup,
            io,
            s3,
            resolver,
            port,
            next: 0,
            asking: None,
            due: true,
        })
    }

    /// Ask the next node for the map, if a round is due and none is out.
    fn ask(&mut self) {
        // A listed node in turn; a name's addresses in turn.
        let node = match self.resolver.as_mut() {
            Some(r) => r.lookup(0).map(|ip| SocketAddr::new(ip, self.port)),
            None => {
                let nodes = &self.setup.nodes;
                nodes.get(self.next % nodes.len().max(1)).copied()
            }
        };
        let (true, None, Some(addr)) = (self.due, self.asking, node) else {
            return;
        };
        (self.due, self.next) = (false, self.next + 1);
        self.s3.aim(Some((addr, crate::shards::host_id(addr))));
        let call = Forward::new(Method::Get, "")
            .with_query(b"x-longshore-membership")
            .into_buf(BufId::new(0));
        let limit = Limit {
            attempts: 1,
            deadline_ns: Some(self.io.now_ns().saturating_add(self.setup.deadline_ns * 4)),
        };
        if self
            .s3
            .forward(&mut self.io, 0, &call, &Options::new(), limit)
            .is_ok()
        {
            self.asking = Some(addr);
        }
        self.s3.aim(None);
    }

    /// Publish the map a node answered with, if one did.
    fn heard(&mut self, membership: &Membership) {
        while let Some(done) = self.s3.poll() {
            let at = self.asking.take();
            let Outcome::Report(report) = done.outcome() else {
                continue;
            };
            let End::Answered(answer) = report.end else {
                continue;
            };
            if answer.status != 200 {
                continue;
            }
            let text = &self.io.buf(BufId::new(0))[..answer.body_len as usize];
            // A node tells its own address as `-`: the one asked.
            if let Some(map) = Shards::read(text, at.map(|a| a.ip())) {
                let _: bool = membership.publish(&map);
            }
        }
    }
}

/// The cache store of an I/O thread: the cache's credentials, path-style
/// for the bucket, one attempt each, its operations aimed at the owner of
/// each key; its HTTP client's sockets, head buffers and tokens from
/// `first`.
pub(super) fn cache_store(
    setup: &CacheSetup,
    (connections, operations): (u32, u32),
    (sock, head, buffer_size): (u32, u32, u32),
) -> Result<Config, String> {
    let http = ClientConfig::builder(connections, sock, head, buffer_size, 8 << 40)
        .request_timeout_ns(setup.deadline_ns.max(100 * MS) * 20)
        .build()
        .map_err(|e| format!("the cache store: {e:?}"))?;
    let any = setup
        .nodes
        .first()
        .copied()
        .unwrap_or(SocketAddr::from(([127, 0, 0, 1], 9000)));
    Ok(Config::new(
        Vendor::S3,
        "cache".into(),
        setup.region.clone(),
        setup.credentials,
        http,
        Endpoint::Fixed(any),
    )
    .with_bucket_in_path(Some(setup.bucket.clone()))
    .with_port(any.port())
    .with_requests_max(operations + crate::client::NOTICES)
    .with_attempts_max(1))
}
