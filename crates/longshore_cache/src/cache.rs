// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The set: its tables, and the calls the program that drives it makes.

use crate::access::Access;
use crate::config::TOKENS_EACH;
use crate::conn::{Conn, Part, State, K_ACCEPT, K_CLOSE, K_TIMER};
use crate::event::Events;
use crate::fill::Fills;
use crate::listen::{
    Listener, Which, K_ACCEPT_SHARED, K_ACCEPT_UNIX, K_CLOSE_SHARED, K_CLOSE_UNIX,
};
use crate::origin::Origin;
use crate::stop::Stop;
use crate::store::DiskFiles;
use crate::store::{Store, StoreError};
use crate::uploads::Uploads;
use crate::{CacheConfig, ConfigError, Counts, Event, Stopper};
use core::cell::RefCell;
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::{BufId, Completion, Io, Limits, Sock, Token};
use longshore_s3::s3::S3;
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
/// a clock but in [`Cache::poll`]'s parts, and never collects completions
/// itself. It owns its store, its fills and its origins' stores, and
/// drives all of them. Everything it uses is allocated by [`Cache::new`].
///
/// A `Cache` is neither `Send` nor `Sync`: nothing of it is shared, so
/// nothing of it is locked. What another thread may do is ask it to stop,
/// through a [`Stopper`].
pub struct Cache {
    pub(crate) cfg: CacheConfig,
    pub(crate) conns: Box<[Conn]>,
    /// The window of each connection: `window` pieces a connection.
    pub(crate) parts: Box<[Part]>,
    /// Each connection's room for the key of its read: the store's
    /// longest key a connection.
    pub(crate) keys: Box<[u8]>,
    /// At the address given, on the shard's Unix-domain socket, and on
    /// the node's shared port.
    pub(crate) listeners: [Listener; 3],
    /// The first of the cache's small buffers.
    pub(crate) small_first: BufId,
    pub(crate) store: Store,
    /// The holds on the store's chunks.
    pub(crate) x: Extents,
    pub(crate) fills: Fills,
    /// The origins' stores, by number, and the bucket each is asked as.
    pub(crate) origins: Box<[S3]>,
    pub(crate) buckets: Box<[Box<[u8]>]>,
    /// The cache's timer is in flight.
    pub(crate) timer: bool,
    /// When the origins are next told the time.
    pub(crate) next_tick: u64,
    pub(crate) events: Events,
    /// Calls relayed to each origin now, from their admission to the
    /// origin's answer.
    pub(crate) writing: Box<[u32]>,
    /// The multipart uploads whose parts the cache keeps.
    pub(crate) uploads: Uploads,
    /// Who may ask for what.
    pub(crate) access: Access,
    /// The mode of each prefix; with none, every key of every origin is
    /// `immutable`.
    pub(crate) modes: Option<crate::modes::Modes>,
    /// Each connection's room for the ETag of a read relayed without
    /// caching: the store's longest a connection.
    pub(crate) etags: Box<[u8]>,
    /// Each connection's room for the header lines of the origin's
    /// answer it passes on, and a refusal's document: of a read relayed
    /// without caching, or of a call relayed.
    pub(crate) heads: Box<[u8]>,
    /// The chunks of the pieces of each connection's body relayed as it
    /// arrives that are at the origin: `serve.stream_chunks` a connection,
    /// piece `p` at `p % stream_chunks` of its own.
    pub(crate) rings: Box<[Option<Extent>]>,
    /// Each connection's relay to the owner of its request's key, if it
    /// is one, or what is left of one winding down.
    pub(crate) hops: Box<[Option<crate::hop::Hop>]>,
    /// The cluster it is a shard of, if any.
    pub(crate) cluster: Option<crate::cluster_calls::Joined>,
    /// Writes answered, and notices of writes taken: wrapping.
    pub(crate) wrote: u32,
    /// Writes at the origin that change their object.
    pub(crate) changing: u32,
    pub(crate) stop: Option<Arc<Stop>>,
    pub(crate) stopping: bool,
    pub(crate) told: Told,
    pub(crate) counts: Counts,
    /// Where the check at rest lists the chunks held beside the store:
    /// room for all of them, made once.
    pub(crate) scratch: RefCell<Vec<Extent>>,
    /// Its certificate and each connection's stream, when it serves TLS.
    #[cfg(feature = "tls-core")]
    pub(crate) secure: Option<crate::secure::Secure>,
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
    /// further on top of them; with `origins`, as many as planned, origin
    /// `n` being the `n`th. Allocates everything the cache will use.
    ///
    /// Refused ([`ConfigError::Origins`]) if the origins are not as many
    /// as planned, if a bucket name is not one S3 gives or is given
    /// twice, or if an origin's store receives bodies of another length
    /// than the store's block.
    pub fn new(
        config: CacheConfig,
        limits: &Limits,
        origins: Vec<Origin>,
    ) -> Result<Cache, ConfigError> {
        let block = config.store.block();
        let twice = |o: &Origin| origins.iter().filter(|p| p.bucket == o.bucket).count() > 1;
        let wrong = |o: &Origin| !o.named_well() || twice(o) || o.s3.buffer_size() != block;
        if origins.len() != usize::from(config.origins()) || origins.iter().any(wrong) {
            return Err(ConfigError::Origins);
        }
        let conns = config.conns() as usize;
        let window = config.sizes.window as usize;
        let key_max = config.store.sizes.key_max as usize;
        let (buckets, origins): (Vec<_>, Vec<_>) =
            origins.into_iter().map(|o| (o.bucket, o.s3)).unzip();
        let fills = config.fills;
        let (uploads, parts) = (config.sizes.uploads, config.sizes.parts);
        // Each piece's chunk, each fetch's, each call's, each part's.
        let held = conns * window + fills.tokens() as usize + conns + (uploads * parts) as usize;
        let origin_count = origins.len();
        Ok(Cache {
            cfg: config,
            conns: vec![Conn::FREE; conns].into_boxed_slice(),
            parts: vec![Part::EMPTY; conns * window].into_boxed_slice(),
            keys: vec![0; conns * key_max].into_boxed_slice(),
            listeners: [Listener::IDLE; 3],
            small_first: limits.small(config.small_base),
            store: Store::new(config.store, limits),
            x: config.store.extents(limits),
            fills: Fills::new(fills),
            origins: origins.into_boxed_slice(),
            buckets: buckets.into_boxed_slice(),
            timer: false,
            next_tick: 0,
            events: Events::NONE,
            writing: vec![0; origin_count].into_boxed_slice(),
            uploads: Uploads::new(uploads, parts, key_max as u32),
            access: Access::Nobody,
            modes: None,
            etags: vec![0; conns * crate::store::ETAG_MOST].into_boxed_slice(),
            heads: vec![0; conns * config.heads_room() as usize].into_boxed_slice(),
            rings: vec![None; conns * config.sizes.stream_chunks as usize].into_boxed_slice(),
            hops: vec![None; conns].into_boxed_slice(),
            cluster: None,
            wrote: 0,
            changing: 0,
            stop: None,
            stopping: false,
            told: Told::No,
            counts: Counts::default(),
            scratch: RefCell::new(Vec::with_capacity(held)),
            #[cfg(feature = "tls-core")]
            secure: None,
            not_shared: PhantomData,
        })
    }

    /// Heed `stopper`: once it is pulled, the cache stops at its next
    /// [`Cache::poll`], as [`Cache::stop`] makes it.
    #[must_use]
    pub fn with_stopper(mut self, stopper: &Stopper) -> Cache {
        self.stop = Some(stopper.shared());
        self
    }

    /// Open the cache files of the store's disk tier: see
    /// [`Store::open_disk`]. The store's report of it comes as an
    /// [`Event::Store`].
    pub fn open_disk<IO: Io>(
        &mut self,
        io: &mut IO,
        files: &DiskFiles<'_>,
    ) -> Result<(), StoreError> {
        self.store.open_disk(io, &mut self.x, files)
    }

    /// Feed a completion: the cache's own, its store's, its key table's,
    /// or an origin's store's. `false` if it is none of these: route it elsewhere.
    pub fn on_completion<IO: Io>(&mut self, io: &mut IO, c: Completion) -> bool {
        let own = c
            .token()
            .get()
            .checked_sub(self.cfg.token_base())
            .filter(|rel| *rel < self.cfg.own_tokens());
        if let Some(rel) = own {
            let (slot, kind) = ((rel / TOKENS_EACH) as usize, rel % TOKENS_EACH);
            if slot == self.conns.len() {
                self.on_listener(io, kind, c.result());
            } else {
                self.on_conn(io, slot, kind, c);
            }
        } else if self.store.on_completion(io, &mut self.x, c) {
            self.store_events(io);
        } else if !self.keys_take(io, c)
            && !self.origins.iter_mut().any(|s3| s3.on_completion(io, c))
        {
            return false;
        }
        #[cfg(feature = "tls-core")]
        self.hand_over(io);
        self.settle();
        true
    }

    /// Drive everything once a turn, after the turn's completions: the
    /// store's writes and reads that wait, the origins' stores on the
    /// cache's schedule and what they finished, the fills that wait or
    /// are slow, the connections' bounds and what waited for room at
    /// the backend, the accept after a failed one, and the cache's
    /// timer. Start to stop if a [`Stopper`] the cache heeds was pulled.
    /// `now_ns` is the backend's clock.
    pub fn poll<IO: Io>(&mut self, io: &mut IO, now_ns: u64) {
        if !self.stopping && self.stop.as_ref().is_some_and(|s| s.asked()) {
            self.stop(io);
        }
        if let Access::Keys(keys) = &mut self.access {
            keys.poll(io, now_ns);
        }
        self.store.poll(io, &mut self.x);
        self.store_events(io);
        self.tick_origins(io, now_ns);
        self.origins_done(io);
        self.poll_streams(io);
        self.poll_membership();
        self.poll_fills(io);
        self.poll_uploads(now_ns);
        self.poll_conns(io, now_ns);
        self.poll_listener(io, now_ns);
        self.keep_timer(io);
        #[cfg(feature = "tls-core")]
        self.hand_over(io);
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
                // A body not yet whole has reached nobody.
                State::Head { .. } | State::Chunk { .. } | State::Inbound { .. } => {
                    self.close(io, i);
                }
                State::Sight(_)
                | State::Wait
                | State::Answer { .. }
                | State::Body
                | State::Relay
                | State::Hop
                | State::Doc { .. } => {
                    self.conns[i].close_after = true;
                }
                State::Free | State::Accepting | State::Closing => {}
            }
        }
        self.settle();
    }

    /// The next thing to report, until `None`.
    pub fn next_event(&mut self) -> Option<Event> {
        if let Some(event) = self.events.pop() {
            return Some(event);
        }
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

    /// The store, to look at.
    #[must_use]
    pub const fn store(&self) -> &Store {
        &self.store
    }

    /// The store and the holds on its chunks, for a program that puts
    /// blocks there itself: one that warms the cache, or a test. What it
    /// takes it releases; the cache's check at rest
    /// ([`Cache::audit`]) knows only the holds of its own.
    pub fn store_mut(&mut self) -> (&mut Store, &mut Extents) {
        (&mut self.store, &mut self.x)
    }

    /// The holds on the store's chunks.
    #[must_use]
    pub const fn extents(&self) -> &Extents {
        &self.x
    }

    /// The fills, to look at.
    #[must_use]
    pub const fn fills(&self) -> &Fills {
        &self.fills
    }

    /// The store of origin `n`, to look at.
    #[must_use]
    pub fn origin(&self, n: u16) -> Option<&S3> {
        self.origins.get(usize::from(n))
    }

    /// Connections open: accepted and not yet closed.
    #[must_use]
    pub fn open(&self) -> u32 {
        let open = |c: &&Conn| !matches!(c.state, State::Free | State::Accepting);
        self.conns.iter().filter(open).count() as u32
    }

    /// Whether nothing is owed a client: no request is being answered,
    /// no connection is closing and no relay to an owner is winding down.
    #[must_use]
    pub fn at_rest(&self) -> bool {
        let idle = |(c, hop): (&Conn, &Option<crate::hop::Hop>)| match c.state {
            State::Free | State::Accepting | State::Head { .. } => {
                c.want == crate::conn::Want::Nothing && hop.is_none()
            }
            State::Sight(_)
            | State::Wait
            | State::Answer { .. }
            | State::Body
            | State::Chunk { .. }
            | State::Inbound { .. }
            | State::Hop
            | State::Relay
            | State::Doc { .. }
            | State::Closing => false,
        };
        self.conns.iter().zip(self.hops.iter()).all(idle)
    }

    /// Whether the cache was asked to stop, by [`Cache::stop`] or through
    /// a [`Stopper`] it has seen pulled.
    #[must_use]
    pub const fn stopping(&self) -> bool {
        self.stopping
    }

    /// Once stopping, tell the program when everything has stopped.
    pub(crate) fn settle(&mut self) {
        if self.stopping
            && self.told == Told::No
            && self.listeners_shut()
            && !self.timer
            && self.fills.at_rest()
            && !self.uploads.any()
            && self.conns.iter().all(|c| c.state == State::Free)
        {
            self.told = Told::Queued;
        }
    }

    pub(crate) fn sock(&self, slot: usize) -> Sock {
        Sock::new(self.cfg.sock_base + 1 + slot as u32)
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

    /// The pieces in the window of connection `i`: the first, and how
    /// many.
    pub(crate) fn window(&self, i: usize) -> (usize, usize) {
        let w = self.cfg.sizes.window as usize;
        (i * w, w)
    }

    /// Hand `c` to the key table, if the cache has one: whether it was
    /// the table's.
    fn keys_take<IO: Io>(&mut self, io: &mut IO, c: Completion) -> bool {
        match &mut self.access {
            Access::Keys(keys) => keys.on_completion(io, c),
            Access::Nobody | Access::Everybody => false,
        }
    }

    /// A completion of the listener's.
    fn on_listener<IO: Io>(&mut self, io: &mut IO, kind: u64, result: i32) {
        match kind {
            K_ACCEPT => self.on_accept(io, Which::Tcp, result),
            K_ACCEPT_UNIX => self.on_accept(io, Which::Unix, result),
            K_CLOSE => self.on_listener_closed(Which::Tcp),
            K_CLOSE_UNIX => self.on_listener_closed(Which::Unix),
            K_ACCEPT_SHARED => self.on_accept(io, Which::Shared, result),
            K_CLOSE_SHARED => self.on_listener_closed(Which::Shared),
            K_TIMER if self.timer => self.timer = false,
            _ => self.counts.stray += 1,
        }
    }
}
