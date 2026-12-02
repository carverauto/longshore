// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The node's thread that learns the cluster: a `Refresher` on a backend
//! of its own, its map published to the membership the node's shards
//! share. Told the node is leaving, it says so in the map it publishes
//! and in what it tells the nodes that ask, from then on.

use crate::build::Backend;
use crate::program::{Members, Program};
use longshore_common::io::{Completions, Limits, Op, Token};
use longshore_s3::shards::Node;
use longshore_s3_cache::membership::Membership;
use longshore_s3_cache::refresher::{Refresher, RefresherConfig, RefresherSizes, Source};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const TOKENS: u64 = 1 << 40;
const HEARTBEAT: u64 = 1 << 50;
const HEARTBEAT_NS: u64 = 10_000_000;

/// What the thread and the node share.
#[derive(Default)]
#[non_exhaustive]
pub struct Flags {
    /// The node is leaving: announce it.
    pub leaving: AtomicBool,
    /// The thread is to end.
    pub stop: AtomicBool,
}

/// The refresher of `program`'s cluster, if it has other nodes: run it
/// until `flags.stop`. Why it could not start, if it could not.
pub fn run<B: Backend>(
    program: &Program,
    nameservers: &[SocketAddr],
    (own, membership): (Node, Arc<Membership>),
    flags: &Flags,
) -> Result<(), String> {
    let source = match &program.members {
        Members::Alone => return Ok(()),
        Members::Nodes(nodes) => Source::Nodes(nodes.clone()),
        Members::Name {
            host,
            port,
            servers,
        } => Source::Name {
            host: host.clone(),
            port: *port,
            servers: if servers.is_empty() {
                nameservers.to_vec()
            } else {
                servers.clone()
            },
        },
    };
    let sizes = RefresherSizes::new(source, TOKENS).with_times(program.every_ns, program.round_ns);
    let base = Limits::BASE
        .with_small_buffer_size(16 * 1024)
        .with_ops_max(1);
    let (limits, cfg) =
        RefresherConfig::plan(base, sizes).map_err(|e| format!("the refresher: {e:?}"))?;
    let mut io = B::build(limits).map_err(|e| format!("the refresher's backend: {e}"))?;
    let mut refresher = Refresher::new(cfg, &limits, own, membership)
        .map_err(|e| format!("the refresher: {e:?}"))?;
    refresher.start(&mut io);
    let beat = Op::Timeout {
        nanos: HEARTBEAT_NS,
    };
    io.submit(Token::new(HEARTBEAT), beat)
        .map_err(|_| "the refresher's timer".to_string())?;
    let mut out = Completions::new(64);
    let mut told = false;
    while !flags.stop.load(Ordering::Acquire) {
        io.tick(true, &mut out)
            .map_err(|e| format!("the refresher's backend: {e}"))?;
        while let Some(c) = out.pop() {
            if c.token().get() == HEARTBEAT {
                refresher.poll(&mut io);
                io.submit(Token::new(HEARTBEAT), beat)
                    .map_err(|_| "the refresher's timer".to_string())?;
            } else {
                let _: bool = refresher.on_completion(&mut io, c);
            }
        }
        if !told && flags.leaving.load(Ordering::Acquire) {
            refresher.set_leaving(true);
            told = true;
        }
    }
    Ok(())
}
