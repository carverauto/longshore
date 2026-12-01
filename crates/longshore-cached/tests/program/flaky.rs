// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A backend whose second build fails at its next tick once told to:
//! core 1's, in a node of no other backends.

use longshore_cached::build::Backend;
use longshore_common::io::posix::PosixIo;
use longshore_common::io::{
    BufId, Busy, Completions, FileId, Io, KeepAlive, Limits, ListenOpts, Op, Sock, Token, Wake,
};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

/// Builds so far, and whether the armed one is to fail now.
pub static BUILT: AtomicU32 = AtomicU32::new(0);
pub static FAIL: AtomicBool = AtomicBool::new(false);

/// `PosixIo`, but for its tick.
pub struct Flaky {
    io: PosixIo,
    armed: bool,
}

impl Backend for Flaky {
    fn build(limits: Limits) -> std::io::Result<Self> {
        let armed = BUILT.fetch_add(1, Ordering::AcqRel) == 1;
        Ok(Flaky {
            io: PosixIo::new(limits)?,
            armed,
        })
    }
}

impl Io for Flaky {
    fn now_ns(&self) -> u64 {
        self.io.now_ns()
    }
    fn unix_secs(&self) -> u64 {
        self.io.unix_secs()
    }
    fn buf(&mut self, id: BufId) -> &mut [u8] {
        self.io.buf(id)
    }
    fn buf_pair(&mut self, a: BufId, b: BufId) -> (&mut [u8], &mut [u8]) {
        self.io.buf_pair(a, b)
    }
    fn register_file(&mut self, path: &str) -> std::io::Result<FileId> {
        self.io.register_file(path)
    }
    fn listen(&mut self, sock: Sock, addr: SocketAddr) -> std::io::Result<SocketAddr> {
        self.io.listen(sock, addr)
    }
    fn listen_with(
        &mut self,
        sock: Sock,
        addr: SocketAddr,
        opts: ListenOpts,
    ) -> std::io::Result<SocketAddr> {
        self.io.listen_with(sock, addr, opts)
    }
    fn listen_unix(&mut self, sock: Sock, path: &str) -> std::io::Result<()> {
        self.io.listen_unix(sock, path)
    }
    fn no_delay(&mut self, on: bool) {
        self.io.no_delay(on);
    }
    fn end_sends(&mut self, sock: Sock, on: bool) {
        self.io.end_sends(sock, on);
    }
    fn keep_alive(&mut self, on: bool) {
        self.io.keep_alive(on);
    }
    fn keep_alive_timing(&mut self, timing: Option<KeepAlive>) {
        self.io.keep_alive_timing(timing);
    }
    fn peer_addr(&self, sock: Sock) -> Option<SocketAddr> {
        self.io.peer_addr(sock)
    }
    fn give_back(&mut self, id: BufId) {
        self.io.give_back(id);
    }
    fn give_back_piece(&mut self, page: BufId, off: u32, len: u32) {
        self.io.give_back_piece(page, off, len);
    }
    fn take_ring_full(&mut self) -> bool {
        self.io.take_ring_full()
    }
    fn ring_full_count(&self) -> u64 {
        self.io.ring_full_count()
    }
    fn measure_segment_sizes(&mut self, on: bool) {
        self.io.measure_segment_sizes(on);
    }
    fn waker(&mut self) -> Option<Arc<dyn Wake>> {
        self.io.waker()
    }
    fn submit(&mut self, token: Token, op: Op) -> Result<(), Busy> {
        self.io.submit(token, op)
    }
    fn submit_chain(&mut self, ops: &[(Token, Op)]) -> Result<(), Busy> {
        self.io.submit_chain(ops)
    }
    fn tick(&mut self, wait: bool, out: &mut Completions) -> std::io::Result<()> {
        if self.armed && FAIL.load(Ordering::Acquire) {
            return Err(std::io::Error::other("a ring that failed"));
        }
        self.io.tick(wait, out)
    }
}
