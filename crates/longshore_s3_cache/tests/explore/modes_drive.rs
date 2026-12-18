// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the explorations of the modes share: one object, `k`, at the
//! origin in an old version, and a change to a new one, through the cache
//! (a client's PUT or DELETE) or around it (`Server::store_object`); the
//! clients that read it; and the driver, which does its acts in their
//! order, each between any two completions as the chooser says, a client
//! that waits for another starting once that one is done.
//!
//! Every request asks for its connection to be closed after its answer,
//! so that each client ends with the whole of one answer. Each answer is
//! judged as a client would: a read is the old version, the new one, a
//! 404 or a 503, bytes and ETag of one version; and a read that started
//! once its mode must see the change ([`Promise`]) is not the old one.

use crate::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use crate::serving_drive::{Run, BOOKS, BYTES, MOVING, ONCE, OWNED, REST};
use crate::serving_world::{Plan, World};
use longshore_common::digest::Digester;
use longshore_common::io::Io;
use longshore_s3_cache::fill::FillSizes;
use longshore_s3_cache::store::Path;
use longshore_sim::choose::Chooser;
use longshore_sim::Faults;

pub const FRESH: &str =
    "no read that starts once its mode must see the change returns the object as it was before";
pub const MIXED: &str =
    "no read is answered with bytes of two versions, or with the bytes of one and the ETag of another";
pub const INVARIANTS: [&str; 8] = [BYTES, ONCE, BOOKS, OWNED, MOVING, REST, FRESH, MIXED];

pub const CASES: [&str; 5] = [
    "a read free to see the old version that got it",
    "a read free to see the old version that got the new one",
    "the change came while a read was in flight",
    "a read bound to see the change that got the new version, or its 404",
    "a read that started after the change, within the period, that got the old version",
];
pub const OLD_FREE: u16 = 1 << 0;
pub const NEW_FREE: u16 = 1 << 1;
const MET: u16 = 1 << 2;
pub const NEW_BOUND: u16 = 1 << 3;
pub const STALE_IN_PERIOD: u16 = 1 << 4;

/// The one key.
pub const KEY: &str = "k";
const LEN: usize = 100;
/// What a client reads at most: its buffer.
const EXPECT: usize = 4096;

/// The bytes of version `v`: 0 the old, 1 the new.
pub fn object(v: u8) -> Vec<u8> {
    (0..LEN)
        .map(|at| (at as u8 ^ 0x5a).wrapping_add(v.wrapping_mul(101)))
        .collect()
}

/// What a client asks of the cache.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Call {
    Get,
    /// The new version, through the cache.
    Put,
    Delete,
}

fn request(call: Call) -> Vec<u8> {
    let target = format!("/bucket/{KEY} HTTP/1.1\r\nHost: cache.test\r\n");
    match call {
        Call::Get => format!("GET {target}Connection: close\r\n\r\n").into_bytes(),
        Call::Put => {
            let head = format!("PUT {target}Content-Length: {LEN}\r\nConnection: close\r\n\r\n");
            [head.into_bytes(), object(1)].concat()
        }
        Call::Delete => {
            format!("DELETE {target}Content-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
        }
    }
}

/// One thing the driver does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Do {
    /// Client `i` sends its call.
    Send(usize, Call),
    /// Client `i` sends its call once client `j` is done.
    SendAfter(usize, Call, usize),
    /// The new version is stored at the origin, around the cache.
    Around,
    /// Once nothing is in flight, the backend's time passes until the
    /// window of the promise after the change is over.
    Wait,
}

/// When a read must see the change: once it starts after it, as the
/// mode sees it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Promise {
    /// `through`: once client `writer` has its write's answer, a 2xx.
    Through(usize),
    /// `validate`: once the object was changed around the cache.
    Validate,
    /// `ttl`: `window_ns` after it was: the period, counted from when
    /// the question that confirmed the old version was sent.
    Ttl { window_ns: u64 },
}

/// A scenario of the modes: the cache's mode file, its promise, the
/// acts, and the cache's state at the start.
#[derive(Clone, Copy)]
pub struct Setup {
    pub modes: &'static str,
    pub promise: Promise,
    pub acts: &'static [Do],
    /// Whether the cache knows the old version at the start, its block
    /// in memory, confirmed at this time on its clock (0: never, as a
    /// path kept from an earlier run).
    pub warm: Option<u64>,
    /// The origin's connections.
    pub conns: u32,
    pub chunks: u32,
}

impl Setup {
    pub fn peers(&self) -> usize {
        self.acts.iter().fold(0, |most, act| match act {
            Do::Send(i, _) | Do::SendAfter(i, _, _) => most.max(i + 1),
            Do::Around | Do::Wait => most,
        })
    }

    pub fn call(&self, i: usize) -> Option<Call> {
        self.acts.iter().find_map(|act| match *act {
            Do::Send(j, call) | Do::SendAfter(j, call, _) if j == i => Some(call),
            Do::Send(..) | Do::SendAfter(..) | Do::Around | Do::Wait => None,
        })
    }

    pub fn deletes(&self) -> bool {
        (0..self.peers()).any(|i| self.call(i) == Some(Call::Delete))
    }
}

/// The scenario: how far to look, what is done, which cases must be
/// reached.
#[derive(Clone, Copy)]
pub struct Moding {
    bounds: Bounds,
    setup: Setup,
    cases: &'static [&'static str],
}

impl Moding {
    pub fn new(bounds: Bounds, setup: Setup) -> Moding {
        Moding {
            bounds,
            setup,
            cases: &[],
        }
    }

    pub fn setup(&self) -> Setup {
        self.setup
    }

    /// Require `cases`, of [`CASES`].
    pub fn cases(mut self, cases: &'static [&'static str]) -> Moding {
        self.cases = cases;
        self
    }
}

/// A run, and the driver's books: the next act, the change and when it
/// came, which clients started after it and which must see it, and what
/// broke.
pub struct Moded {
    pub run: Run,
    pub next: usize,
    pub changed: bool,
    /// When the change came: kept only where the promise counts time.
    pub change_at: u64,
    /// The clients that started after the change, a bit each.
    pub after: u8,
    /// The clients that must see it, a bit each.
    pub bound: u8,
    /// A client bound to see the change got the old version.
    pub stale: bool,
    /// A client got bytes of two versions, or an ETag not its bytes'.
    pub mixed: bool,
    /// The two versions' ETags, fixed at build.
    pub etags: [Vec<u8>; 2],
}

/// The world of `setup`: one object, two versions, and as many clients
/// as its acts name.
fn plan(setup: &Setup) -> Plan {
    Plan {
        peers: setup.peers() as u32,
        chunks: setup.chunks,
        window: 1,
        fills: FillSizes::new(1, 4).with_room(1).with_attempts(1),
        object_most: 4096,
        objects: 1,
        keys: None,
        faults: Faults::NONE,
        conns: setup.conns,
        relays: 2,
        modes: Some(setup.modes),
    }
}

/// Put `body`, the object at `etag`, in the cache's memory tier as if a
/// read had fetched it, its path confirmed at `confirmed_ns`.
fn warm(world: &mut World, (body, etag): (&[u8], &str), confirmed_ns: u64) {
    let (store, x) = world.cache.store_mut();
    let path = Path::new(0, KEY.as_bytes());
    let object = (etag.as_bytes(), body.len() as u64);
    let version = store.learn(x, path, object, confirmed_ns).expect("learned");
    // Described as the origin describes it, as a HEAD would have.
    let lines: [(&[u8], &[u8]); 1] = [(b"Last-Modified", b"Wed, 21 Oct 2015 07:28:00 GMT")];
    assert!(store.describe(path, version, lines));
    let chunk = store.take(x).expect("a chunk");
    world.io.buf(chunk.buf())[..body.len()].copy_from_slice(body);
    store.insert(x, path, (version, 0), chunk).expect("kept");
    let _: bool = store.release(x, chunk);
}

impl Moded {
    /// Whether `act` may come now.
    fn ready(&self, act: Do) -> bool {
        let w = &self.run.world;
        match act {
            Do::Send(..) | Do::Around => true,
            Do::SendAfter(_, _, j) => w.peers[j].done(),
            Do::Wait => w.quiet(),
        }
    }

    fn act(&mut self, act: Do, promise: Promise) {
        match act {
            Do::Send(i, call) | Do::SendAfter(i, call, _) => {
                if self.changed {
                    self.after |= 1 << i;
                }
                if self.bound_now(promise) {
                    self.bound |= 1 << i;
                }
                self.run.world.start(i, &request(call), EXPECT);
            }
            Do::Around => {
                let _: String = self.run.world.put(KEY, &object(1));
                self.change(promise);
            }
            Do::Wait => {
                let Promise::Ttl { window_ns } = promise else {
                    return;
                };
                let until = self.change_at + window_ns;
                while self.run.world.io.now_ns() < until {
                    if !self.run.world.tick() {
                        self.run.ended = true;
                        return;
                    }
                }
            }
        }
    }

    /// Whether a read that starts now must see the change.
    fn bound_now(&self, promise: Promise) -> bool {
        self.changed
            && match promise {
                Promise::Through(_) | Promise::Validate => true,
                Promise::Ttl { window_ns } => {
                    self.run.world.io.now_ns() >= self.change_at + window_ns
                }
            }
    }

    /// The change came: through the cache, the write's answer; around
    /// it, the object stored anew.
    fn change(&mut self, promise: Promise) {
        self.changed = true;
        if let Promise::Ttl { .. } = promise {
            self.change_at = self.run.world.io.now_ns();
        }
        let flying = |p: &crate::peer::Peer| p.at != crate::peer::At::Idle && !p.done();
        if self
            .run
            .world
            .peers
            .iter()
            .any(|p| flying(p) && p.have == 0)
        {
            self.run.cases |= MET;
        }
    }

    /// Under `through`, the change is the writer's answer, a 2xx.
    fn watch(&mut self, promise: Promise) {
        let Promise::Through(writer) = promise else {
            return;
        };
        if self.changed {
            return;
        }
        let answered = crate::modes_judge::answer(self.run.world.received(writer));
        if answered.is_some_and(|a| (200..300).contains(&a.status)) {
            self.change(promise);
        }
    }
}

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for Moding {}

impl Scenario for Moding {
    type World = Moded;

    fn build(&self, chooser: Chooser) -> Moded {
        let mut world = World::new(&plan(&self.setup), chooser);
        let new = world.put(KEY, &object(1));
        let old = world.put(KEY, &object(0));
        if let Some(confirmed_ns) = self.setup.warm {
            warm(&mut world, (&object(0), &old), confirmed_ns);
        }
        Moded {
            run: Run::new(world),
            next: 0,
            changed: false,
            change_at: 0,
            after: 0,
            bound: 0,
            stale: false,
            mixed: false,
            etags: [old.into_bytes(), new.into_bytes()],
        }
    }

    fn chooser<'r>(&self, m: &'r Moded) -> &'r Chooser {
        m.run.world.io.sim.chooser()
    }

    fn chooser_mut<'r>(&self, m: &'r mut Moded) -> &'r mut Chooser {
        m.run.world.io.sim.chooser_mut()
    }

    /// Longshore's objects have no equality: two worlds that reach one
    /// digest are compared by what they do next.
    fn same(&self, _: &Moded, _: &Moded) -> Option<bool> {
        None
    }

    fn step(&self, m: &mut Moded) -> Stepped {
        let acts = self.setup.acts;
        m.run.cases = 0;
        let act = acts.get(m.next).copied();
        let ready = act.is_some_and(|act| m.ready(act));
        match (m.run.world.choose(usize::from(ready)), act) {
            (Some(_), Some(act)) => {
                m.act(act, self.setup.promise);
                m.next += 1;
            }
            (Some(_), None) | (None, _) => {
                if !m.run.world.tick() {
                    m.run.ended = true;
                }
            }
        }
        m.watch(self.setup.promise);
        m.judge(&self.setup);
        if m.run.ended {
            return Stepped::Ended;
        }
        if m.next == acts.len() && m.run.world.quiet() {
            m.run.left |= !m.run.world.let_go(&[KEY]);
            m.run.ended = true;
            return Stepped::Ended;
        }
        Stepped::Going
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, m: &Moded, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        m.run.digest(d);
        d.add(&(m.next, m.changed, m.change_at, m.after, m.bound));
        d.add(&(m.stale, m.mixed));
        into.add(&d.digest());
    }

    fn seen(&self, m: &Moded) -> Seen {
        m.run.seen(&[m.stale, m.mixed], self.cases, &CASES)
    }

    fn invariants(&self) -> &'static [&'static str] {
        &INVARIANTS
    }

    fn cases(&self) -> &'static [&'static str] {
        self.cases
    }

    fn bounds(&self) -> Bounds {
        self.bounds
    }
}
