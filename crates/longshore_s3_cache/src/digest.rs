// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of a cache goes into a model checker's digest.

use crate::access::Access;
use crate::cache::Cache;
use crate::conn::State;
use crate::request::Kind;
use crate::uploads::Up;
use longshore_common::digest::{Digest, Digester};
use longshore_common::io::BufId;

impl Cache {
    /// Every buffer of the cache, and every chunk of its store. A digest
    /// of the simulator leaves them all out, and takes
    /// [`Cache::live_spans`] in their place: behind a head being read and
    /// behind an answer being sent lie bytes of earlier requests that the
    /// cache never reads again, and a chunk keeps the bytes of the last
    /// block it held, either of which would tell apart two caches that
    /// behave alike.
    ///
    /// For tests and model checkers; not covered by the crate's stability
    /// promise.
    pub fn dead_buffers(&self) -> impl Iterator<Item = BufId> + '_ {
        let own = (0..self.conns.len()).flat_map(|i| [self.rx(i), self.tx(i)]);
        own.chain(self.tls_buffers())
            .chain(self.store.dead_buffers())
    }

    /// The bytes the cache will read again, as buffer, start and end: the
    /// part of a head received so far; a head being answered, with what
    /// of the next request waits behind it; the part of an answer's head
    /// not sent yet; the bytes of a piece of a body still to be sent; the
    /// store's own, and the chunks the fills land in.
    ///
    /// For tests and model checkers; not covered by the crate's stability
    /// promise.
    pub fn live_spans(&self) -> impl Iterator<Item = (BufId, u32, u32)> + '_ {
        let heads = self.conns.iter().enumerate().filter_map(|(i, c)| {
            let rx = (self.rx(i), 0, c.head_len + c.ahead);
            match c.state {
                State::Free | State::Accepting | State::Closing => None,
                State::Head { have } | State::Chunk { have } => {
                    Some([(self.rx(i), 0, have), (self.tx(i), 0, 0)])
                }
                State::Sight(_)
                | State::Wait
                | State::Body
                | State::Inbound { .. }
                | State::Relay
                | State::Doc { .. } => Some([rx, (self.tx(i), 0, 0)]),
                State::Answer { off, len } => Some([rx, (self.tx(i), off, len)]),
                // A relay's head and the owner's, both as far as they are.
                State::Hop => Some([rx, (self.tx(i), 0, self.cfg.head_max)]),
            }
        });
        // A body as far as it came, and a listing's document still to go.
        let calls = self.conns.iter().filter_map(|c| {
            let w = c.write;
            let chunk = w.chunk?.buf();
            // A block of a read relayed without caching, landing.
            if c.read.pass && w.relaying {
                return Some((chunk, 0, self.cfg.store.block()));
            }
            Some(match c.state {
                State::Inbound { have } => (chunk, 0, have),
                State::Doc { off, len } => (chunk, off, len),
                // A body whole, on its way to the origin; a listing's
                // document come, its head on its way.
                State::Relay if w.has_body() => (chunk, 0, w.len),
                State::Answer { .. } if w.kind == Kind::ListV2 => (chunk, 0, w.len),
                State::Free
                | State::Accepting
                | State::Head { .. }
                | State::Sight(_)
                | State::Wait
                | State::Answer { .. }
                | State::Body
                | State::Chunk { .. }
                | State::Hop
                | State::Relay
                | State::Closing => (chunk, 0, 0),
            })
        });
        let kept = self
            .uploads
            .kept
            .iter()
            .filter_map(|k| Some((k.chunk?.buf(), 0, k.len)));
        let parts = self.parts.iter().filter_map(|p| {
            let chunk = p.at.chunk()?;
            Some((chunk.buf(), p.off + p.sent, p.off + p.len))
        });
        let block = self.cfg.store.block();
        heads
            .flatten()
            .chain(self.tls_spans())
            .chain(parts)
            .chain(calls)
            .chain(kept)
            .chain(self.store.live_spans())
            .chain(self.fills.live_spans(block))
    }
}

/// Everything that can change what the cache does next. Every field is
/// named, so that a new one cannot be left out without a decision.
impl Digest for Cache {
    fn digest(&self, d: &mut Digester) {
        let Cache {
            // Fixed when the cache is built.
            cfg: _,
            small_first: _,
            buckets: _,
            modes: _,
            conns,
            parts,
            // Of each connection's room for a key, the key of its read.
            keys: _,
            listeners,
            store,
            x,
            fills,
            origins,
            timer,
            next_tick,
            events,
            writing,
            uploads,
            access,
            // With the connections: each read's ETag, if it needs one,
            // and the lines of an answer from the origin it passes on.
            etags: _,
            heads: _,
            rings,
            hops,
            cluster,
            wrote,
            changing,
            stop,
            stopping,
            told,
            // Counts for the program; the cache never reads them.
            counts: _,
            // Room for the check at rest, which changes nothing.
            scratch: _,
            // Holds nothing.
            not_shared: _,
            #[cfg(feature = "tls-core")]
            secure,
        } = self;
        d.add(&parts);
        self.digest_conns(conns, d);
        d.add(&(writing, wrote, changing));
        // Each connection's chunks at the origin and relay to an owner.
        d.add(&(&rings[..], &hops[..]));
        d.add(&cluster.as_ref().map(crate::cluster_calls::Joined::state));
        for (u, entry) in uploads.table.iter().enumerate() {
            d.add(&entry);
            if entry.up != Up::Free {
                d.add(&uploads.parts_of(u));
                d.add(&uploads.key(u));
            }
        }
        d.add(&listeners);
        store.digest(d);
        d.add(&x);
        fills.digest(d);
        for s3 in origins.iter() {
            s3.digest(d);
        }
        d.add(&(timer, next_tick));
        for event in events.iter() {
            d.add(&event);
        }
        // How requests are authorized. A key table has no digest yet: no
        // exploration verifies requests, and one that does is to give it
        // one.
        d.add(&match access {
            Access::Nobody => 0u8,
            Access::Keys(_) => 1,
            Access::Everybody => 2,
        });
        // A stop asked for and not yet seen changes the next poll.
        d.add(&(stop.as_ref().map(|s| s.asked()), stopping, told));
        #[cfg(feature = "tls-core")]
        if let Some(s) = secure {
            s.digest(d);
        }
    }
}

/// Each connection's TLS; the certificate is fixed.
#[cfg(feature = "tls-core")]
impl Digest for crate::secure::Secure {
    fn digest(&self, d: &mut Digester) {
        d.add(&self.sides);
        d.add(&self.ready);
        for stream in self.streams.iter() {
            stream.digest(d);
        }
    }
}

impl Cache {
    /// Each connection, and of a connection being answered the keys in
    /// its room and the ETag a read relayed without caching names.
    fn digest_conns(&self, conns: &[crate::conn::Conn], d: &mut Digester) {
        d.add(&conns);
        let key_max = self.cfg.store.sizes.key_max as usize;
        for (i, c) in conns.iter().enumerate() {
            if !matches!(c.state, State::Free | State::Accepting | State::Head { .. }) {
                d.add(&self.path_of(i).key());
                d.add(&self.keys[i * key_max..i * key_max + c.write.key_len as usize]);
                d.add(&(c.read.pass, self.pass_etag(i), self.pass_heads(i)));
                d.add(self.said_of(i));
            }
        }
    }

    /// The TLS buffers of the connections: none in the clear.
    fn tls_buffers(&self) -> impl Iterator<Item = BufId> + '_ {
        let (first, count) = (self.cfg.tls_first, self.cfg.tls_size.min(1));
        let conns = self.conns.len() as u32 * count;
        (0..2 * conns).map(move |n| BufId::new(first + n))
    }

    /// The bytes of the TLS buffers the streams will read again.
    #[cfg(feature = "tls-core")]
    fn tls_spans(&self) -> impl Iterator<Item = (BufId, u32, u32)> + '_ {
        let streams = self.secure.as_ref().map(|s| &s.streams[..]);
        streams
            .into_iter()
            .flatten()
            .flat_map(longshore_stream::Stream::live)
    }

    /// No TLS buffers, no bytes of them.
    #[cfg(not(feature = "tls-core"))]
    #[expect(
        clippy::unused_self,
        reason = "the same call as with TLS, which reads the streams"
    )]
    fn tls_spans(&self) -> impl Iterator<Item = (BufId, u32, u32)> + '_ {
        core::iter::empty()
    }
}
