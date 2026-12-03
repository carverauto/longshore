// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A cache as a shard of a cluster: the node it is a core of, the map of
//! the cluster's shards it last saw, and the two calls that tell them.
//!
//! `GET /?x-longshore-shards` is answered with the node's own shards: its
//! name, its cores' ports, and whether it is leaving. The other nodes'
//! refreshers ask it, so it needs no signature: it tells nothing but the
//! ports the cluster's network has open. `GET /?x-longshore-membership`
//! is answered with the whole map, its version first, each node with its
//! address: for a client that routes to the owner of a key itself. It is
//! a client's call, signed like any other where the cache verifies
//! requests. Both are told as `longshore_s3::shards` writes a map, from a
//! chunk, as a document is.

use crate::cache::Cache;
use crate::conn::{Answer, Doc, State, Write, K_SEND};
use crate::membership::Membership;
use crate::refusal::Refusal;
use crate::request::Kind;
use longshore_common::io::Io;
use longshore_http_client::head::HeadWriter;
use longshore_s3::shards::{Node, Shards};
use std::sync::Arc;

/// What a cache knows of the cluster it is a shard of.
pub(crate) struct Joined {
    /// The node it is a core of, as it tells itself.
    pub(crate) own: Node,
    /// Its core of the node.
    pub(crate) core: u16,
    membership: Arc<Membership>,
    /// The count of maps published when it took the one it holds.
    seen: u64,
    /// The map it last took.
    pub(crate) map: Shards,
    /// The directory of the node's cores' sockets, its length.
    unix: ([u8; crate::hop::PATH_MOST], usize),
}

/// The two calls of the cluster.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ClusterCall {
    /// The node's own shards.
    Shards,
    /// The whole map.
    Membership,
}

impl ClusterCall {
    /// The call `method` on `target` is, if it is one.
    pub(crate) fn of(method: &[u8], target: &[u8]) -> Option<ClusterCall> {
        // A query of a name and an empty value is the name alone, as a
        // signed request writes it.
        let target = target.strip_suffix(b"=").unwrap_or(target);
        match (method, target) {
            (b"GET", b"/?x-longshore-shards") => Some(ClusterCall::Shards),
            (b"GET", b"/?x-longshore-membership") => Some(ClusterCall::Membership),
            _ => None,
        }
    }
}

impl Joined {
    /// The directory of the node's cores' sockets, if it was given.
    pub(crate) fn unix_dir(&self) -> Option<&[u8]> {
        (self.unix.1 > 0).then(|| &self.unix.0[..self.unix.1])
    }

    /// What of it decides what the cache does: its node, its core and the
    /// map it holds, for a digest.
    #[cfg(feature = "sim")]
    pub(crate) fn state(&self) -> (&Node, u16, &Shards) {
        (&self.own, self.core, &self.map)
    }
}

impl Cache {
    /// Make the cache core `core` of the node `own`, its map of the
    /// cluster the one `membership` holds.
    pub fn join(&mut self, own: Node, core: u16, membership: Arc<Membership>) {
        let (seen, map) = membership.since(u64::MAX).unwrap_or((0, Shards::new()));
        self.cluster = Some(Joined {
            own,
            core,
            membership,
            seen,
            map,
            unix: ([0; crate::hop::PATH_MOST], 0),
        });
    }

    /// The directory the node's cores' Unix-domain sockets are in, each
    /// `longshore-<core>.sock`: a request for a key another core owns is
    /// relayed to it there. Ignored for a cache that is no shard, or a
    /// path too long for a socket's.
    pub fn with_unix_dir(&mut self, dir: &str) {
        let Some(j) = self.cluster.as_mut() else {
            return;
        };
        if let Some(room) = j.unix.0.get_mut(..dir.len()) {
            room.copy_from_slice(dir.as_bytes());
            j.unix.1 = dir.len();
        }
    }

    /// The map of the cluster the cache holds, if it is a shard of one.
    #[must_use]
    pub fn shards(&self) -> Option<&Shards> {
        self.cluster.as_ref().map(|j| &j.map)
    }

    /// Take the map published since the one held, if one was.
    pub(crate) fn poll_membership(&mut self) {
        let Some(j) = self.cluster.as_mut() else {
            return;
        };
        if let Some((seen, map)) = j.membership.since(j.seen) {
            (j.seen, j.map) = (seen, map);
        }
    }

    /// Answer the cluster's `call` of `i`, closing after it if `close`:
    /// with `signed` whether its signature holds, where it must.
    pub(crate) fn cluster_call<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        call: ClusterCall,
        (close, signed): (bool, bool),
    ) {
        let Some(j) = self.cluster.as_ref() else {
            return self.refuse(io, i, Refusal::NotImplemented, (close, false));
        };
        if call == ClusterCall::Membership && !signed {
            return self.refuse(io, i, Refusal::Denied, (close, false));
        }
        let (map, own) = match call {
            // The node as its map has it, which says once it is leaving;
            // as it joined if the map does not have it yet.
            ClusterCall::Shards => {
                let own = j.map.nodes().find(|n| n.name() == j.own.name()).copied();
                let own = own.unwrap_or(j.own);
                (Shards::new().with(own).unwrap_or_default(), true)
            }
            ClusterCall::Membership => (j.map, false),
        };
        let Some(chunk) = self.store.take(&mut self.x) else {
            return self.refuse(io, i, Refusal::Busy, (close, false));
        };
        let Some(len) = map.write(io.buf(chunk.buf()), own) else {
            let _: bool = self.store.release(&mut self.x, chunk);
            return self.refuse(io, i, Refusal::Internal, (close, false));
        };
        let mut w = HeadWriter::response(io.buf(self.tx(i)), 200, "OK");
        let w = w
            .header("Content-Type", b"text/plain")
            .header_u64("Content-Length", len as u64);
        let w = if close {
            w.header("Connection", b"close")
        } else {
            w
        };
        let Ok(head) = w.finish() else {
            let _: bool = self.store.release(&mut self.x, chunk);
            return self.refuse(io, i, Refusal::Internal, (close, false));
        };
        let c = &mut self.conns[i];
        c.write = Write {
            kind: Kind::Notice,
            chunk: Some(chunk),
            len: len as u32,
            doc: Doc::Chunk,
            ..Write::NONE
        };
        (c.answer, c.close_after) = (Answer::Shards, close);
        (c.state, c.since) = (
            State::Answer {
                off: 0,
                len: head as u32,
            },
            0,
        );
        self.submit(io, i, K_SEND);
    }
}

#[cfg(test)]
#[path = "cluster_calls_tests.rs"]
mod tests;
