// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The set: its tables, and the calls the program that drives it makes.

use crate::config::TOKENS_EACH;
use crate::conn::{bit, Conn, State, Want, K_ACCEPT, K_CLOSE, K_RECV, K_SEND};
use crate::listen::Listener;
use crate::stop::Stop;
use crate::{CacheConfig, Counts, Event, Stopper};
use longshore_common::io::{BufId, Busy, Completion, Io, Limits, Op, Sock, Token};
use std::marker::PhantomData;
use std::sync::Arc;

/// Whether the program has been told the cache stopped.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Told {
    No,
    Queued,
    Taken,
}

/// A cache: one thread's, on that thread's backend.
///
/// It is driven like `longshore_tcp`'s `Net` and `longshore_file`'s
/// `Files`: it borrows the backend on each call, never waits, never reads
/// a clock and never collects completions itself. Everything it uses is
/// allocated by [`Cache::new`].
///
/// A `Cache` is neither `Send` nor `Sync`: nothing of it is shared, so
/// nothing of it is locked. What another thread may do is ask it to stop,
/// through a [`Stopper`].
pub struct Cache {
    pub(crate) cfg: CacheConfig,
    pub(crate) conns: Box<[Conn]>,
    pub(crate) listener: Listener,
    /// The first of the cache's small buffers.
    pub(crate) small_first: BufId,
    pub(crate) stop: Option<Arc<Stop>>,
    pub(crate) stopping: bool,
    pub(crate) told: Told,
    pub(crate) counts: Counts,
    /// A cache belongs to the thread that drives it.
    pub(crate) not_shared: PhantomData<*const ()>,
}

// A `Cache` that could be sent or shared would fail to build here: either
// would make the choice between the two impls ambiguous.
const _: fn() = || {
    trait AmbiguousIfSend<A> {
        fn check() {}
    }
    impl<T: ?Sized> AmbiguousIfSend<()> for T {}
    impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}
    trait AmbiguousIfSync<A> {
        fn check() {}
    }
    impl<T: ?Sized> AmbiguousIfSync<()> for T {}
    impl<T: ?Sized + Sync> AmbiguousIfSync<u8> for T {}
    let _: fn() = <Cache as AmbiguousIfSend<_>>::check;
    let _: fn() = <Cache as AmbiguousIfSync<_>>::check;
};

impl Cache {
    /// The cache `config` plans, on a backend built from `limits`: the
    /// `Limits` [`CacheConfig::plan`] returned, or `Limits` planned
    /// further on top of them. Allocates everything the cache will use.
    #[must_use]
    pub fn new(config: CacheConfig, limits: &Limits) -> Cache {
        Cache {
            cfg: config,
            conns: vec![Conn::FREE; config.conns() as usize].into_boxed_slice(),
            listener: Listener::IDLE,
            small_first: limits.small(config.small_base),
            stop: None,
            stopping: false,
            told: Told::No,
            counts: Counts::default(),
            not_shared: PhantomData,
        }
    }

    /// Heed `stopper`: once it is pulled, the cache stops at its next
    /// [`Cache::poll`], as [`Cache::stop`] makes it.
    #[must_use]
    pub fn with_stopper(mut self, stopper: &Stopper) -> Cache {
        self.stop = Some(stopper.shared());
        self
    }

    /// Feed a completion. `false` if its token is not the cache's: route
    /// it elsewhere.
    pub fn on_completion<IO: Io>(&mut self, io: &mut IO, c: Completion) -> bool {
        let Some(rel) = c
            .token()
            .get()
            .checked_sub(self.cfg.token_base())
            .filter(|rel| *rel < self.cfg.tokens())
        else {
            return false;
        };
        let (slot, kind) = ((rel / TOKENS_EACH) as usize, rel % TOKENS_EACH);
        if slot == self.conns.len() {
            self.on_listener(io, kind, c.result());
        } else {
            self.on_conn(io, slot, kind, c.result());
        }
        self.settle();
        true
    }

    /// Submit what waited for room at the backend, start to stop if a
    /// [`Stopper`] the cache heeds was pulled, and accept again once the
    /// wait after a failed accept is over. `now_ns` is the backend's
    /// clock. Call it once a turn, after the turn's completions.
    pub fn poll<IO: Io>(&mut self, io: &mut IO, now_ns: u64) {
        if !self.stopping && self.stop.as_ref().is_some_and(|s| s.asked()) {
            self.stop(io);
        }
        for i in 0..self.conns.len() {
            match self.conns[i].want {
                Want::Nothing => {}
                Want::Recv => self.submit(io, i, K_RECV),
                Want::Send => self.submit(io, i, K_SEND),
                Want::Close => self.submit(io, i, K_CLOSE),
            }
        }
        self.poll_listener(io, now_ns);
        self.settle();
    }

    /// Stop: close the listener, close every connection that is not being
    /// answered, and close the others once their answers are sent.
    /// [`Event::Stopped`] follows when all of it is done. Stopping twice
    /// is stopping once.
    pub fn stop<IO: Io>(&mut self, io: &mut IO) {
        if self.stopping {
            return;
        }
        self.stopping = true;
        self.close_listener(io);
        for i in 0..self.conns.len() {
            match self.conns[i].state {
                State::Head { .. } => self.close(io, i),
                State::Answer { .. } => self.conns[i].close_after = true,
                State::Free | State::Accepting | State::Closing => {}
            }
        }
        self.settle();
    }

    /// The next thing to report, until `None`.
    pub fn next_event(&mut self) -> Option<Event> {
        if self.told == Told::Queued {
            self.told = Told::Taken;
            return Some(Event::Stopped);
        }
        None
    }

    /// The cache's counts since it was built.
    #[must_use]
    pub const fn counts(&self) -> Counts {
        self.counts
    }

    /// Connections open: accepted and not yet closed.
    #[must_use]
    pub fn open(&self) -> u32 {
        let open = |c: &&Conn| !matches!(c.state, State::Free | State::Accepting);
        self.conns.iter().filter(open).count() as u32
    }

    /// Whether nothing is owed a client: no answer is being sent and no
    /// connection is closing.
    #[must_use]
    pub fn at_rest(&self) -> bool {
        let idle = |c: &Conn| match c.state {
            State::Free | State::Accepting | State::Head { .. } => c.want == Want::Nothing,
            State::Answer { .. } | State::Closing => false,
        };
        self.conns.iter().all(idle)
    }

    /// Whether the cache was asked to stop, by [`Cache::stop`] or through
    /// a [`Stopper`] it has seen pulled.
    #[must_use]
    pub const fn stopping(&self) -> bool {
        self.stopping
    }

    /// Once stopping, tell the program when everything has stopped.
    fn settle(&mut self) {
        if self.stopping
            && self.told == Told::No
            && self.listener.is_shut()
            && self.conns.iter().all(|c| c.state == State::Free)
        {
            self.told = Told::Queued;
        }
    }

    pub(crate) fn sock(&self, slot: usize) -> Sock {
        Sock::new(self.cfg.sock_base + 1 + slot as u32)
    }

    pub(crate) fn listener_sock(&self) -> Sock {
        Sock::new(self.cfg.sock_base)
    }

    /// The buffer connection `slot` receives into.
    pub(crate) fn rx(&self, slot: usize) -> BufId {
        BufId::new(self.small_first.get() + 2 * slot as u32)
    }

    /// The buffer connection `slot` answers from.
    pub(crate) fn tx(&self, slot: usize) -> BufId {
        BufId::new(self.small_first.get() + 2 * slot as u32 + 1)
    }

    /// The token of operation `kind` of `slot`, the listener's being the
    /// slot behind the connections'.
    pub(crate) fn token(&self, slot: usize, kind: u64) -> Token {
        Token::new(self.cfg.token_base() + slot as u64 * TOKENS_EACH + kind)
    }

    /// Submit operation `kind` of connection `i` as its state says, or
    /// leave it wanting if the backend has no room.
    pub(crate) fn submit<IO: Io>(&mut self, io: &mut IO, i: usize, kind: u64) {
        let sock = self.sock(i);
        let (op, want) = match (kind, self.conns[i].state) {
            (K_RECV, State::Head { have }) => (
                Op::Recv {
                    sock,
                    buf: self.rx(i),
                    off: have,
                    len: self.cfg.head_max - have,
                },
                Want::Recv,
            ),
            (K_SEND, State::Answer { off, len }) => (
                Op::Send {
                    sock,
                    buf: self.tx(i),
                    off,
                    len: len - off,
                    zero_copy: false,
                },
                Want::Send,
            ),
            (K_CLOSE, State::Closing) => (Op::Close { sock }, Want::Close),
            // Not an operation of a slot in this state: nothing to submit.
            _ => return,
        };
        match io.submit(self.token(i, kind), op) {
            Ok(()) => {
                self.conns[i].flying |= bit(kind);
                self.conns[i].want = Want::Nothing;
            }
            Err(Busy) => self.conns[i].want = want,
        }
    }

    /// A completion of the listener's.
    fn on_listener<IO: Io>(&mut self, io: &mut IO, kind: u64, result: i32) {
        match kind {
            K_ACCEPT => self.on_accept(io, result),
            K_CLOSE => self.on_listener_closed(),
            _ => self.counts.stray += 1,
        }
    }
}
