// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A backend that does nothing: it keeps what it is given, and the test
//! says what completed. A unit test of the cache's transitions then sees
//! every operation the cache submits and decides every result, among them
//! results the simulator has no way to produce.

use core::cell::Cell;
use longshore_common::io::{BufId, Busy, Completions, FileId, Io, Limits, Op, Sock, Token};
use std::io;
use std::net::SocketAddr;

/// The backend: a pool, and the operations submitted to it, in order.
pub struct FakeIo {
    pub limits: Limits,
    pub pool: Vec<u8>,
    /// Every operation accepted, with its token.
    pub submitted: Vec<(Token, Op)>,
    /// Operations it still takes; past that it is `Busy`. `None`: any.
    pub room: Option<u32>,
    /// What `listen` answers with: the address asked, or this error.
    pub listen_error: Option<io::ErrorKind>,
    pub clock: Cell<u64>,
}

impl FakeIo {
    pub fn new(limits: Limits) -> FakeIo {
        FakeIo {
            limits,
            pool: vec![0; limits.pool_bytes()],
            submitted: Vec::new(),
            room: None,
            listen_error: None,
            clock: Cell::new(0),
        }
    }

    /// How often the clock was read.
    pub fn clock_reads(&self) -> u64 {
        self.clock.get()
    }
}

impl Io for FakeIo {
    fn now_ns(&self) -> u64 {
        self.clock.set(self.clock.get() + 1);
        0
    }

    fn unix_secs(&self) -> u64 {
        self.clock.set(self.clock.get() + 1);
        0
    }

    fn buf(&mut self, id: BufId) -> &mut [u8] {
        let (at, len) = self.limits.span(id);
        &mut self.pool[at..at + len]
    }

    fn buf_pair(&mut self, a: BufId, b: BufId) -> (&mut [u8], &mut [u8]) {
        self.limits.pair(&mut self.pool, a, b)
    }

    fn register_file(&mut self, _path: &str) -> io::Result<FileId> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    fn listen(&mut self, _sock: Sock, addr: SocketAddr) -> io::Result<SocketAddr> {
        match self.listen_error {
            Some(kind) => Err(io::Error::from(kind)),
            None => Ok(addr),
        }
    }

    fn listen_unix(&mut self, _sock: Sock, _path: &str) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    fn give_back(&mut self, _id: BufId) {}

    fn submit(&mut self, token: Token, op: Op) -> Result<(), Busy> {
        match self.room {
            Some(0) => return Err(Busy),
            Some(n) => self.room = Some(n - 1),
            None => {}
        }
        self.submitted.push((token, op));
        Ok(())
    }

    fn submit_chain(&mut self, _ops: &[(Token, Op)]) -> Result<(), Busy> {
        Err(Busy)
    }

    fn tick(&mut self, _wait: bool, _out: &mut Completions) -> io::Result<()> {
        Ok(())
    }
}
