// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `Io` for [`SimIo`]: every method handed on to the engine.

use super::SimIo;
use longshore_common::io::{
    BufId, Busy, Completions, FileId, Io, KeepAlive, ListenOpts, Op, Sock, Token, Wake,
};
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;

/// A method with a default body that is not handed on would compile and
/// run the default instead of the engine's; the lint names it.
#[deny(clippy::missing_trait_methods)]
impl Io for SimIo {
    #[inline]
    fn now_ns(&self) -> u64 {
        self.engine.now_ns()
    }

    #[inline]
    fn unix_secs(&self) -> u64 {
        self.engine.unix_secs()
    }

    #[inline]
    fn buf(&mut self, id: BufId) -> &mut [u8] {
        self.engine.buf(id)
    }

    #[inline]
    fn buf_pair(&mut self, a: BufId, b: BufId) -> (&mut [u8], &mut [u8]) {
        self.engine.buf_pair(a, b)
    }

    #[inline]
    fn register_file(&mut self, path: &str) -> io::Result<FileId> {
        self.engine.register_file(path)
    }

    #[inline]
    fn listen(&mut self, sock: Sock, addr: SocketAddr) -> io::Result<SocketAddr> {
        self.engine.listen(sock, addr)
    }

    #[inline]
    fn listen_with(
        &mut self,
        sock: Sock,
        addr: SocketAddr,
        opts: ListenOpts,
    ) -> io::Result<SocketAddr> {
        self.engine.listen_with(sock, addr, opts)
    }

    #[inline]
    fn listen_unix(&mut self, sock: Sock, path: &str) -> io::Result<()> {
        self.engine.listen_unix(sock, path)
    }

    #[inline]
    fn no_delay(&mut self, on: bool) {
        self.engine.no_delay(on);
    }

    #[inline]
    fn end_sends(&mut self, sock: Sock, on: bool) {
        self.engine.end_sends(sock, on);
    }

    #[inline]
    fn keep_alive(&mut self, on: bool) {
        self.engine.keep_alive(on);
    }

    #[inline]
    fn keep_alive_timing(&mut self, timing: Option<KeepAlive>) {
        self.engine.keep_alive_timing(timing);
    }

    #[inline]
    fn peer_addr(&self, sock: Sock) -> Option<SocketAddr> {
        self.engine.peer_addr(sock)
    }

    #[inline]
    fn give_back(&mut self, id: BufId) {
        self.engine.give_back(id);
    }

    #[inline]
    fn give_back_piece(&mut self, page: BufId, off: u32, len: u32) {
        self.engine.give_back_piece(page, off, len);
    }

    #[inline]
    fn take_ring_full(&mut self) -> bool {
        self.engine.take_ring_full()
    }

    #[inline]
    fn ring_full_count(&self) -> u64 {
        self.engine.ring_full_count()
    }

    #[inline]
    fn measure_segment_sizes(&mut self, on: bool) {
        self.engine.measure_segment_sizes(on);
    }

    #[inline]
    fn waker(&mut self) -> Option<Arc<dyn Wake>> {
        self.engine.waker()
    }

    #[inline]
    fn submit(&mut self, token: Token, op: Op) -> Result<(), Busy> {
        self.engine.submit(token, op)
    }

    #[inline]
    fn submit_chain(&mut self, ops: &[(Token, Op)]) -> Result<(), Busy> {
        self.engine.submit_chain(ops)
    }

    #[inline]
    fn tick(&mut self, wait: bool, out: &mut Completions) -> io::Result<()> {
        self.engine.tick(wait, out)
    }
}
