// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Deterministic virtual world ([`Virtual`]) and [`SimIo`], the engine over it.

use crate::choose::{Chooser, Fault, Kind, LongshoreFaults};
use longshore_common::io::engine::{Attempt, World};
use longshore_common::io::{
    count_result, BufId, FileId, Limits, Op, Sock, Wake, ECONNRESET, ENFILE, ENOBUFS, ENOENT, EPIPE,
};
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use ultrastate_sim::{Disk, DiskFaults, NetConfig, NetFaults, Sockets};

mod area;
mod digest;
mod disk;
mod disk_api;
mod faults;
mod net;
mod ops;
mod ops_armed;
mod sim_io;
mod world;
pub use sim_io::SimIo;

/// Fault probabilities, in parts per million, evaluated per attempt.
#[derive(Clone, Copy, Debug, Default, Hash)]
pub struct Faults {
    pub(crate) connect_refused: u32,
    pub(crate) reset: u32,
    pub(crate) short_send: u32,
    pub(crate) partial_recv: u32,
    pub(crate) bit_flip: u32,
    pub(crate) delay: u32,
    pub(crate) udp_drop: u32,
    pub(crate) reorder: u32,
    pub(crate) copied: u32,
    pub(crate) ring_full: u32,
}

/// Virtual time added per tick.
pub(super) const STEP_NS: u64 = 100_000;
/// Ticks `tick(wait = true)` spins with nothing completing before reporting a deadlock.
pub(super) const STALL_TICKS: u32 = 100_000;

pub(super) struct SimWaker(pub(super) Arc<AtomicBool>);

impl Wake for SimWaker {
    fn wake(&self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Deterministic virtual world driven by [`Engine`](longshore_common::io::engine::Engine).
pub struct Virtual {
    pub(super) faults: Faults,
    pub(super) rng: Chooser,
    pub(super) now: u64,
    pub(super) sockets: Sockets,
    /// Registered files and their current contents; `None` means absent.
    pub(super) files: Vec<Option<Vec<u8>>>,
    /// The simulated disk the `FileSlot` file operations run on, once a
    /// test sets it up.
    pub(super) disk: Option<Disk>,
    /// The disk's fault rates, kept for a disk set up later.
    pub(super) disk_faults: DiskFaults,
    /// The number of the last file operation submitted, from 1.
    pub(super) file_op_seq: u64,
    pub(super) ring_base: u32,
    pub(super) ring_free: Box<[u16]>,
    pub(super) ring_free_len: usize,
    pub(super) ring_in_free: Box<[bool]>,
    /// The receive area's pages and the pieces out of them.
    pub(super) area: area::Area,
    /// A receive found no room to report in, this tick.
    pub(super) ring_full: bool,
    /// How many times one did, ever.
    pub(super) ring_full_count: u64,
    pub(super) accept_start: u32,
    pub(super) accept_len: u32,
    /// Slots populated by `Op::ArmedAccept`: `io_uring` multishot accept does
    /// not supply a peer address, so `peer_addr` returns `None` for them until
    /// reused by a normal accept, connect, or close.
    pub(super) armed_accepted: Box<[bool]>,
    pub(super) keep_timing: Option<longshore_common::io::KeepAlive>,
    pub(super) no_delay: bool,
    pub(super) keep_alive: bool,
}

impl Virtual {
    /// Default capacity of the simulated route and cut tables.
    pub(super) const DEFAULT_ROUTES: u32 = 64;
    pub(super) const DEFAULT_CUTS: u32 = 64;

    /// A world with the slots `limits` asks for, all free, and no disk. `seed`
    /// decides every random choice; `faults` says how often the network
    /// misbehaves.
    pub fn new(limits: Limits, seed: u64, faults: Faults) -> Self {
        Self::with_chooser(limits, seed, faults, Chooser::seeded(seed))
    }

    /// A world like [`new`](Self::new) whose random choices are made by
    /// `chooser`. `seed` still sets the receive area's one fixed size.
    pub fn with_chooser(limits: Limits, seed: u64, faults: Faults, chooser: Chooser) -> Self {
        Self::with_chooser_and_tables(
            limits,
            seed,
            faults,
            chooser,
            Self::DEFAULT_ROUTES,
            Self::DEFAULT_CUTS,
        )
    }

    /// A world like [`with_chooser`](Self::with_chooser) with custom route and
    /// cut table capacities allocated once at setup.
    pub fn with_chooser_and_tables(
        limits: Limits,
        seed: u64,
        faults: Faults,
        chooser: Chooser,
        max_routes: u32,
        max_cuts: u32,
    ) -> Self {
        let mut sockets = Sockets::new(
            NetConfig::BASE
                .with_sockets_max(limits.sockets_max())
                .with_max_routes(max_routes)
                .with_max_cuts(max_cuts),
        );
        sockets.set_faults(net::net_faults(faults));
        let ring_count = limits.ring_buffers() as usize;
        Self {
            faults,
            rng: chooser,
            now: 0,
            sockets,
            files: Vec::new(),
            disk: None,
            disk_faults: DiskFaults::NONE,
            file_op_seq: 0,
            ring_base: limits.ring_base(),
            ring_free: (0..limits.ring_buffers() as u16).rev().collect(),
            ring_free_len: ring_count,
            ring_in_free: vec![true; ring_count].into_boxed_slice(),
            area: area::Area::new(&limits, seed),
            ring_full: false,
            ring_full_count: 0,
            accept_start: limits.accept_range_start(),
            accept_len: limits.accept_range_len(),
            armed_accepted: vec![false; limits.sockets_max() as usize].into_boxed_slice(),
            keep_timing: None,
            no_delay: false,
            keep_alive: false,
        }
    }

    pub(super) fn power_loss(&mut self) {
        self.drop_process();
        if let Some(disk) = self.disk.as_mut() {
            disk.power_loss(&mut self.rng);
        }
    }

    pub(super) fn process_exit(&mut self) {
        self.drop_process();
        if let Some(disk) = self.disk.as_mut() {
            disk.process_exit();
        }
    }

    /// What a process takes with it when it ends: its sockets, and the
    /// buffers and pages the backend lent it.
    fn drop_process(&mut self) {
        self.sockets.drop_process();
        self.armed_accepted.fill(false);
        let n = self.ring_free.len();
        for (i, slot) in self.ring_free.iter_mut().enumerate() {
            *slot = (n - 1 - i) as u16;
        }
        self.ring_free_len = n;
        self.ring_in_free.fill(true);
        self.area.reset();
    }
}

impl SimIo {
    /// The chooser, for a driver that puts its own decisions through it,
    /// so that one script answers the driver's and the simulator's alike.
    pub fn chooser_mut(&mut self) -> &mut Chooser {
        &mut self.world_mut().rng
    }

    /// Where this simulator's random choices come from, and for a scripted
    /// chooser what it was asked.
    pub fn chooser(&self) -> &Chooser {
        &self.world().rng
    }

    /// Pieces of the receive area that are out, and pages with a piece
    /// out, by the simulator's own count: for a test that does not trust
    /// the counters of the code it tests.
    pub fn pieces_out(&mut self) -> (usize, usize) {
        self.world_mut().area.out()
    }

    /// The lengths of the last stream packets sent, oldest first, into
    /// `into` (at most 256 are kept): how many were written there, and how
    /// many were ever sent. Every send on a stream socket is one packet.
    pub fn last_packets(&mut self, into: &mut [u32]) -> (usize, u64) {
        self.world().sockets.last_packets(into)
    }

    /// Replace the network fault rates given at construction, from now on:
    /// for a test that wants a clean set-up and faults after it.
    pub fn set_faults(&mut self, faults: Faults) {
        let w = self.world_mut();
        w.faults = faults;
        w.sockets.set_faults(net::net_faults(faults));
    }

    /// Advance the virtual wall clock by `ns` nanoseconds (saturating).
    ///
    /// Callers should advance virtual time while idle (or when advancing
    /// retention clocks across long durations); `Engine` timers compare
    /// against `world.now_ns()` on the next `tick`.
    pub fn advance_ns(&mut self, ns: u64) {
        let w = self.world_mut();
        w.now = w.now.saturating_add(ns);
    }

    /// Advance the virtual wall clock by `secs` seconds (saturating).
    ///
    /// Equivalent to [`Self::advance_ns`] with `secs.saturating_mul(1_000_000_000)`.
    pub fn advance_secs(&mut self, secs: u64) {
        self.advance_ns(secs.saturating_mul(1_000_000_000));
    }

    /// Simulate whole-machine power loss: drop all in-flight socket and file
    /// ops with no completions, free all sockets and file slots, clear timers
    /// and the waker flag, and settle unsynced disk writes and directory
    /// changes in order using the simulator's seed.
    pub fn power_loss(&mut self) {
        self.reset_for_power_loss();
        self.world_mut().power_loss();
    }

    /// Simulate the process being killed and started again on the same
    /// machine: drop all in-flight socket and file ops with no completions,
    /// free all sockets and file slots, clear timers and the waker flag.
    /// The disk keeps everything that was written, synced or not, and
    /// every name: the kernel holds what a process wrote when it dies. An
    /// operation that was in flight had no effect.
    pub fn process_exit(&mut self) {
        self.reset_for_power_loss();
        self.world_mut().process_exit();
    }

    /// Set or remove the contents of a registered file, as an operator
    /// replacing a credentials file would. Test setup, so it may allocate.
    pub fn set_file(&mut self, file: FileId, contents: Option<&[u8]>) {
        self.world_mut().files[file.get() as usize] = contents.map(|c| c.to_vec());
    }

    /// Give the listener at `listener` another address, `addr`, as a store
    /// with several front ends has. Test setup, so it may allocate.
    ///
    /// # Panics
    ///
    /// If active routes exceed the table capacity (64 by default; configure
    /// larger topologies with [`Self::with_table_sizes`]).
    pub fn route(&mut self, addr: SocketAddr, listener: SocketAddr, segment_size: u32) {
        let res = self.world_mut().sockets.route(addr, listener, segment_size);
        assert!(res.is_ok(), "route table capacity exceeded");
    }

    /// Cut the sockets `socks` off from `addr`, as a partition between a
    /// party that owns those sockets and a node there: a connect across
    /// it is never answered, as a lost SYN, and a connection across it is
    /// reset at once. Test setup, so it may allocate.
    ///
    /// # Panics
    ///
    /// If active cuts exceed the table capacity (64 by default; configure
    /// larger topologies with [`Self::with_table_sizes`]).
    pub fn cut(&mut self, socks: core::ops::Range<u32>, addr: SocketAddr) {
        let res = self.world_mut().sockets.cut_reset(socks, addr);
        assert!(res.is_ok(), "cut table capacity exceeded");
    }

    /// Mend every cut: what connects from here reaches its address again.
    pub fn heal(&mut self) {
        self.world_mut().sockets.heal();
    }

    /// The largest segment the simulated path could carry, which connects
    /// to routed addresses report next to their own size. 0 is unknown.
    pub fn set_path_limit(&mut self, path_limit: u32) {
        self.world_mut().sockets.set_path_limit(path_limit);
    }

    /// Connects to the routed address `addr` that reached its listener.
    pub fn route_connects(&self, addr: SocketAddr) -> u64 {
        self.world().sockets.route_connects(addr)
    }

    /// Bind a UDP socket for a simulated server. Not part of `Io`: production
    /// code never serves UDP.
    ///
    /// # Panics
    ///
    /// If `sock` is out of range.
    pub fn bind_udp(&mut self, sock: Sock, addr: SocketAddr) {
        let res = self.world_mut().sockets.bind_udp(sock.get(), addr);
        assert!(res.is_ok(), "bind_udp socket out of range");
    }
}
