// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The operations of a script, begun and judged: each request is one
//! connection of one client, and when it has ended its answer is judged
//! against the origin's history and the bounds its key's mode sets.

use super::history::Stamp;
use super::oracle;
use super::script::{Op, Shape};
use super::world::{World, ADDR, BEHAVIORS, LARGE, ORIGIN, REQUEST_NS};
use super::{promise, Promise, Setup, KEYS, MS, PERIOD_NS};
use crate::peer::{At, End};
use longshore_common::io::{Io, Op as IoOp, Token};
use std::net::SocketAddr;

/// What a request in flight is.
#[derive(Clone)]
pub enum What {
    Read(Shape),
    /// A PUT through the cache, of these bytes.
    Put(Vec<u8>),
    Delete,
    Notice,
    /// A DELETE at the origin, around the cache.
    Erase,
}

impl core::fmt::Debug for What {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            What::Read(shape) => write!(f, "Read({shape:?})"),
            What::Put(body) => write!(f, "Put({} bytes, ETag {})", body.len(), oracle::tag(body)),
            What::Delete => write!(f, "Delete"),
            What::Notice => write!(f, "Notice"),
            What::Erase => write!(f, "Erase"),
        }
    }
}

/// A request in flight: what, of which key, since when, and for a read
/// the bound its answer's version is held to: held at some moment of a
/// step at or after the first, and of the clock at or after the second.
#[derive(Clone, Debug)]
pub struct Pending {
    pub what: What,
    pub key: usize,
    pub start: Stamp,
    pub bound: (u64, u64),
}

/// How long the harness waits for a request to be answered.
const PATIENCE_NS: u64 = 5_000 * MS;

/// `len` bytes of their own, the `n`th object written: its first byte
/// is `n`, so that no two writes of a run are of the same bytes, one
/// byte long or more, as long as it writes fewer than 256 times. Two of
/// the same bytes would have one ETag, and the history could not tell
/// whose lines describe the version.
fn bytes(n: u64, len: usize) -> Vec<u8> {
    let word = |at: usize| {
        let mut x = (n << 32) ^ at as u64;
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (x ^ (x >> 31)).to_le_bytes()
    };
    let mut out: Vec<u8> = (0..len.div_ceil(8)).flat_map(word).collect();
    out.truncate(len);
    if let Some(first) = out.first_mut() {
        *first = n as u8;
    }
    out
}

/// A request to the cache: `method` of `target` of the bucket, closing
/// after its answer, with `more` header lines and `body`.
fn request(method: &str, target: &str, more: &str, body: &[u8]) -> Vec<u8> {
    let length = match method {
        "GET" | "HEAD" => String::new(),
        _ => format!("Content-Length: {}\r\n", body.len()),
    };
    let head = format!(
        "{method} /bucket/{target} HTTP/1.1\r\nHost: cache.test\r\nConnection: close\r\n\
         {length}{more}\r\n"
    );
    [head.as_bytes(), body].concat()
}

impl World {
    /// The origin holds every key, at sizes `seed` picks, before the run.
    pub fn stock(&mut self, seed: u64) -> Result<(), String> {
        self.disk_ready()?;
        for k in 0..KEYS.len() {
            let size = super::script::SIZES[(seed as usize + k) % super::script::SIZES.len()];
            self.write_around(k, size, false);
        }
        Ok(())
    }

    /// Do `op`.
    pub fn act(&mut self, op: Op, setup: &Setup<'_>) -> Result<(), String> {
        match op {
            Op::Read { client, key, shape } => {
                let (verb, more) = match shape {
                    Shape::Whole => ("GET", String::new()),
                    Shape::Head => ("HEAD", String::new()),
                    Shape::Part(range) => ("GET", range.line()),
                };
                let ask = request(verb, KEYS[key], &more, b"");
                self.begin(client, (ADDR, ask), What::Read(shape), key)
            }
            Op::Put { client, key, size } => {
                self.books.made += 1;
                let body = bytes(self.books.made, size);
                // Lines of its own, which every read of it carries back.
                let made = self.books.made;
                let lines = vec![
                    (
                        "Content-Type".to_string(),
                        format!("application/x-made-{made}"),
                    ),
                    ("x-amz-meta-made".to_string(), made.to_string()),
                ];
                let more: String = lines.iter().map(|(n, v)| format!("{n}: {v}\r\n")).collect();
                self.history.written_with(&body, lines);
                let ask = request("PUT", KEYS[key], &more, &body);
                self.begin(client, (ADDR, ask), What::Put(body), key)
            }
            Op::Delete { client, key } => {
                let ask = request("DELETE", KEYS[key], "", b"");
                self.begin(client, (ADDR, ask), What::Delete, key)
            }
            Op::Notice { client, key } => {
                let target = format!("{}?x-longshore-notice", KEYS[key]);
                let ask = request("POST", &target, "", b"");
                self.begin(client, (ADDR, ask), What::Notice, key)
            }
            Op::Around { key, size } => {
                self.write_around(key, size, true);
                Ok(())
            }
            Op::Erase { key } => {
                let ask = format!(
                    "DELETE /{} HTTP/1.1\r\nHost: bucket.objects.test\r\nConnection: close\r\n\r\n",
                    KEYS[key]
                );
                self.begin(2, (ORIGIN, ask.into_bytes()), What::Erase, key)
            }
            Op::Steps(n) => (0..n).try_for_each(|_| self.step()),
            Op::Pass(ns) => self.wait(ns),
            Op::Restart if setup.restarts => self.restart(),
            Op::Misbehave(n) if setup.misbehave && self.books.scripted < 16 => {
                self.books.scripted += 1;
                self.server.script(BEHAVIORS[n % BEHAVIORS.len()]);
                Ok(())
            }
            Op::Settle | Op::Restart | Op::Misbehave(_) => self.settle(),
        }
    }

    /// Store new bytes of `size` at key `k` at the origin, at once.
    fn write_around(&mut self, k: usize, size: usize, around: bool) {
        self.books.made += 1;
        let body = bytes(self.books.made, size);
        let etag = self.server.store_object(&format!("/{}", KEYS[k]), &body);
        assert_eq!(
            etag,
            Some(oracle::tag(&body).as_bytes()),
            "the origin's ETag"
        );
        let now = self.now();
        self.history.record(k, Some(&body), now);
        if around {
            let _: &mut u64 = self.books.around[k].get_or_insert(now.step);
        }
    }

    /// Step until `ns` more of the backend's time have passed.
    fn wait(&mut self, ns: u64) -> Result<(), String> {
        let until = self.io_now() + ns;
        while self.io_now() < until {
            self.step()?;
        }
        Ok(())
    }

    fn io_now(&self) -> u64 {
        self.now().ns
    }

    /// Step until client `i` has nothing in flight. A request not
    /// answered in time fails the run without faults; with them, the
    /// client gives up on it and hangs up, as one does on an origin that
    /// stalls.
    fn idle(&mut self, i: usize) -> Result<(), String> {
        let until = self.io_now() + PATIENCE_NS;
        while self.pending[i].is_some() {
            if self.io_now() > until && self.peers[i].end.is_none() {
                if self.clean {
                    return Err(format!("client {i} not answered: {:?}", self.pending[i]));
                }
                self.give_up(i);
            }
            self.step()?;
        }
        Ok(())
    }

    /// Client `i` hangs up on its request: what it received is judged.
    fn give_up(&mut self, i: usize) {
        let p = &mut self.peers[i];
        // The operation in flight, which the close ends.
        let kind = match p.at {
            At::Connecting => Some(0),
            At::Sending { .. } => Some(1),
            At::Receiving => Some(2),
            At::Idle | At::Stalled | At::Closing | At::Done => None,
        };
        self.stale[i] = kind.map(|k| p.token_base + k);
        (p.end, p.at) = (Some(End::Failed(-110)), At::Closing);
        let close = IoOp::Close { sock: p.sock };
        self.io
            .submit(Token::new(p.token_base + 3), close)
            .expect("a client's close");
    }

    /// Step until every client has nothing in flight.
    pub fn settle(&mut self) -> Result<(), String> {
        (0..self.peers.len()).try_for_each(|i| self.idle(i))
    }

    /// Client `i` sends `ask` to `to`, once its last request has ended.
    fn begin(
        &mut self,
        i: usize,
        (to, ask): (SocketAddr, Vec<u8>),
        what: What,
        key: usize,
    ) -> Result<(), String> {
        self.idle(i)?;
        let start = self.now();
        // A request through the cache touches its key; a delete around
        // it is a write around it.
        let books = &mut self.books;
        let first = match what {
            What::Erase => &mut books.around[key],
            What::Read(_) | What::Put(_) | What::Delete | What::Notice => &mut books.touched[key],
        };
        let _: &mut u64 = first.get_or_insert(start.step);
        if matches!(what, What::Notice) {
            books.noticing[key] = Some((start.step, u64::MAX));
        }
        let bound = self.bound(key, start);
        self.peers[i].start(&mut self.io, to, &ask, LARGE);
        self.pending[i] = Some(Pending {
            what,
            key,
            start,
            bound,
        });
        Ok(())
    }

    /// The bound a read of key `k` that starts at `start` is held to.
    fn bound(&self, k: usize, start: Stamp) -> (u64, u64) {
        let b = &self.books;
        match promise(k) {
            Promise::Relayed | Promise::Validate => (start.step, 0),
            Promise::Ttl => {
                let ns = start.ns.saturating_sub(PERIOD_NS + REQUEST_NS);
                (b.wrote[k], ns)
            }
            Promise::Through => (b.wrote[k].max(b.noticed[k]).max(b.restart), 0),
            Promise::Immutable => (b.touched[k].unwrap_or(start.step).max(b.wrote_since[k]), 0),
        }
    }

    /// Judge every request that has ended, and make its client ready
    /// for another.
    pub fn finish(&mut self) -> Result<(), String> {
        for i in 0..self.peers.len() {
            if !self.peers[i].done() || self.stale[i].is_some() {
                continue;
            }
            let Some(p) = self.pending[i].take() else {
                continue;
            };
            let got = self.peers[i].received(&mut self.io).to_vec();
            let peer = self.peers[i];
            self.peers[i] = crate::peer::Peer::new(peer.sock, (peer.tx, peer.rx), peer.token_base);
            let judged = match &p.what {
                What::Read(shape) => self.read_ended(&p, *shape, &got),
                What::Put(_) | What::Delete | What::Notice | What::Erase => {
                    self.write_ended(&p, &got)
                }
            };
            judged.map_err(|e| {
                format!(
                    "{e}\n  client {i}: {:?} of {} ({:?}) from {:?}, bound {:?}, ended {:?}\n  history: {}",
                    p.what,
                    KEYS[p.key],
                    promise(p.key),
                    p.start,
                    p.bound,
                    peer.end,
                    self.history.describe(p.key)
                )
            })?;
        }
        Ok(())
    }
}
