// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the exploration of fills runs on: the cache's store, the S3
//! store that fetches into it and the in-tree origin, on one simulated
//! backend whose every choice is the chooser's; and a driver that plays
//! the requests of a cache, which read blocks of an object that changes
//! underneath them.

use longshore_common::io::extents::Extents;
use longshore_common::io::{BufId, Completions, Io, Op, Token};
use longshore_common::sim::choose::Chooser;
use longshore_common::sim::digest::{Digest, Digester};
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::server::{Behavior, Server};
use longshore_s3::s3::S3;
use longshore_s3_cache::fill::{Failure, FillSizes, Fills, Outcome, Parts, Waiter};
use longshore_s3_cache::store::{block_count, block_len, Clock, Path, Store, Version, BLOCK_MIN};
use std::net::SocketAddr;

use crate::fills_setup::{client, object, origin, plan, ADDR, MS};

pub const BLOCK: u32 = BLOCK_MIN;
/// The object: a whole block and a hundred bytes more, in each of its
/// versions, so that a block of one is of the length of the other's.
pub const SIZE: usize = BLOCK as usize + 100;
pub const KEY: &str = "a";
const PATH: Path<'static> = Path::new(0, KEY.as_bytes());
const TARGET: &str = "/a";
/// Memory chunks: both blocks of a version, and one for each request to
/// the origin in flight.
pub const CHUNKS: u32 = 4;
/// How often the S3 store hears the time.
const BEAT_NS: u64 = 100 * MS;
const BEAT: u64 = 1 << 50;
/// How often a request starts over: after the path was learned, and
/// after the object changed.
const TRIES: u8 = 3;

/// What a request asked of the fills last.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Asked {
    Sight,
    Want(Version),
}

/// A request of the cache that waits for the fills.
#[derive(Clone, Copy, Hash, Debug)]
pub struct Request {
    tag: u64,
    block: u32,
    waiter: Waiter,
    asked: Asked,
    tries: u8,
}

/// Which invariant is broken, by its place in the scenario's list.
pub const BYTES: usize = 0;
pub const ONCE: usize = 1;
pub const BOOKS: usize = 2;
pub const OWNED: usize = 3;
pub const MOVING: usize = 4;
pub const REST: usize = 5;

/// Which case was reached, by its place in the scenario's list.
pub const JOINED: u8 = 0;
pub const QUEUED: u8 = 1;
pub const RACED: u8 = 2;
pub const OUTRAN: u8 = 3;
pub const CHANGED: u8 = 4;
pub const ANEW: u8 = 5;
pub const LEFT: u8 = 6;

/// One run: the backend, the cache's store and fills, the origin and the
/// store that asks it, and the driver's books.
pub struct World {
    pub io: SimIo,
    pub store: Store,
    pub x: Extents,
    pub s3: [S3; 1],
    pub server: Server,
    pub fills: Fills,
    pub out: Completions,
    /// Every object the origin was given, by its ETag, the first first.
    pub history: Vec<(Vec<u8>, Vec<u8>)>,
    /// The version the store first knew the object at.
    pub first: Option<Version>,
    pub pending: Vec<Request>,
    pub next_tag: u64,
    pub broken: [bool; 6],
    pub cases: u8,
}

/// What a fetch works on, of world `$w`, borrowed beside its fills.
macro_rules! parts {
    ($w:ident) => {
        Parts::<'_, SimIo, Clock>::new(&mut $w.io, &mut $w.x, &mut $w.store, &mut $w.s3)
    };
}

impl World {
    pub fn new(chooser: Chooser, faults: Faults, sizes: FillSizes) -> World {
        let (limits, config) = plan();
        let mut io = SimIo::with_chooser(limits, 1, faults, chooser);
        let mut server = origin();
        let _: SocketAddr = server.start(&mut io, ADDR).expect("the origin listens");
        let bytes = object(1);
        let etag = server
            .store_object(TARGET, &bytes)
            .expect("stored")
            .to_vec();
        let mut s3 = client(&limits, sizes.requests());
        s3.start(&mut io);
        io.submit(Token::new(BEAT), Op::Timeout { nanos: BEAT_NS })
            .expect("the timer");
        World {
            io,
            store: Store::new(config, &limits),
            x: config.extents(&limits),
            s3: [s3],
            server,
            fills: Fills::new(sizes),
            out: Completions::new(32),
            history: vec![(etag, bytes)],
            first: None,
            pending: Vec::new(),
            next_tag: 1,
            broken: [false; 6],
            cases: 0,
        }
    }

    /// Whether nothing waits for the origin and no answer is left.
    pub fn quiet(&self) -> bool {
        self.fills.at_rest()
    }

    /// A request for block `block` of the object, as the cache knows it:
    /// a question to the origin first if it does not.
    pub fn read(&mut self, block: u32) {
        let tag = self.next_tag;
        self.next_tag += 1;
        self.ask(tag, block, 0);
    }

    /// Request `tag` asks again, for the `tries`-th time.
    fn ask(&mut self, tag: u64, block: u32, tries: u8) {
        let before = self.fills.in_flight() + self.fills.queued();
        let known = self.store.known(PATH).map(|known| known.version());
        let (asked, got) = match known {
            Some(version) => {
                let wanted = self
                    .fills
                    .want(&mut parts!(self), PATH, (version, block), tag);
                (Asked::Want(version), wanted)
            }
            None => (Asked::Sight, self.fills.sight(&mut parts!(self), PATH, tag)),
        };
        // Refused: as a request the cache answers at once.
        let Ok(waiter) = got else {
            return;
        };
        if self.fills.in_flight() + self.fills.queued() == before {
            self.cases |= 1 << JOINED;
        }
        self.pending.push(Request {
            tag,
            block,
            waiter,
            asked,
            tries,
        });
    }

    /// The origin stalls the next request it is sent.
    pub fn stall(&mut self) {
        self.server.script(Behavior::Stall);
    }

    /// The object is stored anew at the origin, by someone else, with
    /// other bytes of the same length.
    pub fn change(&mut self) {
        let bytes = object(self.history.len() as u8 + 1);
        let stored = self.server.store_object(TARGET, &bytes);
        let etag = stored.expect("stored again").to_vec();
        self.history.push((etag, bytes));
    }

    /// The request that has waited longest goes away.
    pub fn leave(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let gone = self.pending.remove(0);
        self.broken[ONCE] |= !self.fills.leave(gone.waiter);
        self.cases |= 1 << LEFT;
    }

    /// Hand the fills every operation of the S3 store that ended, let
    /// them start what waits and race what is slow, and take every
    /// answer they have.
    pub fn collect(&mut self) {
        while let Some(done) = self.s3[0].poll() {
            let mine = self.fills.on_done(&mut parts!(self), done);
            self.broken[OWNED] |= !mine;
        }
        self.fills.poll(&mut parts!(self));
        if self.fills.queued() > 0 {
            self.cases |= 1 << QUEUED;
        }
        if self.fills.racing() > 0 {
            self.cases |= 1 << RACED;
        }
        if self.first.is_none() {
            self.first = self.store.known(PATH).map(|known| known.version());
        }
        while let Some((tag, outcome)) = self.fills.next_answer() {
            self.answered(tag, outcome);
        }
    }

    /// Request `tag` is answered with `outcome`.
    fn answered(&mut self, tag: u64, outcome: Outcome) {
        let Some(at) = self.pending.iter().position(|r| r.tag == tag) else {
            self.broken[ONCE] = true;
            return;
        };
        let r = self.pending.remove(at);
        let again = r.tries + 1 < TRIES;
        match (r.asked, outcome) {
            (Asked::Sight, Outcome::Filled) if again => self.ask(tag, r.block, r.tries + 1),
            (Asked::Want(version), Outcome::Filled) => {
                self.judge(version, r.block);
                if self.fills.racing() > 0 {
                    self.cases |= 1 << OUTRAN;
                }
                if Some(version) != self.first {
                    self.cases |= 1 << ANEW;
                }
            }
            (Asked::Want(_), Outcome::Failed(Failure::Changed)) => {
                self.cases |= 1 << CHANGED;
                if again {
                    self.ask(tag, r.block, r.tries + 1);
                }
            }
            (Asked::Sight | Asked::Want(_), Outcome::Filled | Outcome::Failed(_)) => {}
        }
    }

    /// Block `block` of `version`, if the store has it, is the bytes of
    /// the object that version is of; and no version but the one the
    /// store knows has a block.
    fn judge(&mut self, version: Version, block: u32) {
        let Some(chunk) = self.store.find(&mut self.x, version, block) else {
            return;
        };
        let current = self.store.known(PATH).filter(|at| at.version() == version);
        let object = current.and_then(|now| {
            let named = |(etag, _): &&(Vec<u8>, Vec<u8>)| etag.as_slice() == now.etag();
            self.history.iter().find(named)
        });
        let good = object.is_some_and(|(_, bytes)| {
            let len = block_len(bytes.len() as u64, BLOCK, u64::from(block)) as usize;
            let from = block as usize * BLOCK as usize;
            self.io.peek(chunk.buf())[..len] == bytes[from..from + len]
        });
        self.broken[BYTES] |= !good;
        let _: bool = self.store.release(&mut self.x, chunk);
    }

    /// One tick of the backend, its completions handed to whoever owns
    /// them. `false` if the simulator can go no further.
    pub fn tick(&mut self) -> bool {
        if self.io.tick(true, &mut self.out).is_err() {
            self.broken[MOVING] = true;
            return false;
        }
        while let Some(c) = self.out.pop() {
            if c.token().get() == BEAT {
                self.s3[0].tick(&mut self.io);
                let beat = Op::Timeout { nanos: BEAT_NS };
                let again = self.io.submit(Token::new(BEAT), beat);
                self.broken[MOVING] |= again.is_err();
            } else if !self.store.on_completion(&mut self.io, &mut self.x, c)
                && !self.s3[0].on_completion(&mut self.io, c)
            {
                self.broken[OWNED] |= !self.server.on_completion(&mut self.io, c);
            }
        }
        true
    }

    /// Whether the books of fills and store agree.
    pub fn audit(&mut self) {
        let held: Vec<_> = self.fills.held().collect();
        let fills = self.fills.audit(&self.x).is_ok();
        let store = self.store.audit(&self.x, &held).is_ok();
        self.broken[BOOKS] |= !(fills && store);
    }

    /// At the end: nobody waits, no chunk is held but by a block, and
    /// every block the store holds is its version's.
    pub fn end(&mut self) {
        self.broken[ONCE] |= !self.pending.is_empty();
        let kept = self.store.memory_blocks() + self.x.free_count();
        self.broken[REST] |= kept != CHUNKS as usize;
        let Some(known) = self.store.known(PATH) else {
            return;
        };
        let version = known.version();
        for block in 0..block_count(known.size(), BLOCK) {
            self.judge(version, block as u32);
        }
    }

    /// All of the world that can change what a run does next.
    pub fn digest(&self, d: &mut Digester) {
        // The chunks of the store, and the buffers of the origin's
        // connections that are idle: what lies in them is history.
        let store = self.store.dead_buffers();
        let dead: Vec<BufId> = store.chain(self.server.dead_buffers()).collect();
        self.io.digest_except(&dead, d);
        self.store.digest(d);
        let spans = self.store.live_spans().chain(self.fills.live_spans(BLOCK));
        for (buf, from, to) in spans {
            d.add(&(buf, from, to));
            d.add_contents(&self.io.peek(buf)[from as usize..to as usize]);
        }
        d.add(&self.x);
        self.s3[0].digest(d);
        self.server.digest(d);
        self.fills.digest(d);
        self.out.digest(d);
        // The objects are of the history's length: their bytes follow
        // from it.
        d.add(&self.history.len());
        d.add(&(self.first, &self.pending, self.next_tag));
        d.add(&self.broken);
    }
}
