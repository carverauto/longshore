// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A backend that watches the zero-copy sends. The simulator copies what
//! a send takes at the moment it takes it; a card reads the buffer until
//! the send's last completion. So the bytes of each zero-copy send are
//! kept as they were when it was submitted, and compared with its buffer
//! after every tick and every completion handed out, until its last
//! completion: a buffer written while a send still reads it is a send
//! that would have carried other bytes.

use longshore_common::io::{BufId, Busy, Completion, Completions, FileId, Io, Op, Sock, Token};
use longshore_common::sim::digest::Digester;
use longshore_common::sim::SimIo;
use std::io;
use std::net::SocketAddr;

/// A zero-copy send in flight.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Flying {
    token: u64,
    buf: BufId,
    off: u32,
    /// Its bytes, as they were when it was submitted; once taken, as many
    /// as it took.
    bytes: Vec<u8>,
    /// Its first completion has come: its bytes are taken, and its buffer
    /// still read.
    taken: bool,
}

/// The simulator, and the zero-copy sends in flight on it.
pub struct Watched {
    pub sim: SimIo,
    pub flying: Vec<Flying>,
    /// A buffer was written while a zero-copy send still read it.
    pub torn: bool,
}

impl Watched {
    pub fn new(sim: SimIo) -> Watched {
        Watched {
            sim,
            flying: Vec::new(),
            torn: false,
        }
    }

    /// Zero-copy sends in flight.
    pub fn sends(&self) -> usize {
        self.flying.len()
    }

    /// Compare each send in flight with its buffer.
    pub fn check(&mut self) {
        let sim = &self.sim;
        let moved = |f: &Flying| {
            let from = f.off as usize;
            sim.peek(f.buf)[from..from + f.bytes.len()] != f.bytes[..]
        };
        self.torn |= self.flying.iter().any(moved);
    }

    /// `c` was handed out: the first completion of a zero-copy send
    /// marks it taken, its last ends it. Two sends of one token in
    /// flight at once (only a deliberate bug makes them) end in the
    /// order they were taken.
    pub fn completed(&mut self, c: Completion) {
        let token = c.token().get();
        let mine = |f: &&mut Flying| f.token == token;
        if c.more() {
            let first = self.flying.iter_mut().filter(mine).find(|f| !f.taken);
            if let Some(f) = first {
                f.taken = true;
                f.bytes.truncate(usize::try_from(c.result()).unwrap_or(0));
            }
            return;
        }
        let ends = |taken: bool| {
            let at = |f: &Flying| f.token == token && f.taken == taken;
            self.flying.iter().position(at)
        };
        if let Some(at) = ends(true).or_else(|| ends(false)) {
            let _: Flying = self.flying.remove(at);
        }
    }

    /// The sends in flight, with the bytes each must still find.
    pub fn digest(&self, d: &mut Digester) {
        d.add(&self.flying);
        d.add(&self.torn);
    }
}

impl Io for Watched {
    fn now_ns(&self) -> u64 {
        self.sim.now_ns()
    }

    fn unix_secs(&self) -> u64 {
        self.sim.unix_secs()
    }

    fn buf(&mut self, id: BufId) -> &mut [u8] {
        self.sim.buf(id)
    }

    fn buf_pair(&mut self, a: BufId, b: BufId) -> (&mut [u8], &mut [u8]) {
        self.sim.buf_pair(a, b)
    }

    fn register_file(&mut self, path: &str) -> io::Result<FileId> {
        self.sim.register_file(path)
    }

    fn listen(&mut self, sock: Sock, addr: SocketAddr) -> io::Result<SocketAddr> {
        self.sim.listen(sock, addr)
    }

    fn listen_unix(&mut self, sock: Sock, path: &str) -> io::Result<()> {
        self.sim.listen_unix(sock, path)
    }

    fn no_delay(&mut self, on: bool) {
        self.sim.no_delay(on);
    }

    fn give_back(&mut self, id: BufId) {
        self.sim.give_back(id);
    }

    fn measure_segment_sizes(&mut self, on: bool) {
        self.sim.measure_segment_sizes(on);
    }

    fn submit(&mut self, token: Token, op: Op) -> Result<(), Busy> {
        self.sim.submit(token, op)?;
        if let Op::SendZc { buf, off, len, .. } = op {
            let from = off as usize;
            self.flying.push(Flying {
                token: token.get(),
                buf,
                off,
                bytes: self.sim.peek(buf)[from..from + len as usize].to_vec(),
                taken: false,
            });
        }
        Ok(())
    }

    fn submit_chain(&mut self, ops: &[(Token, Op)]) -> Result<(), Busy> {
        self.sim.submit_chain(ops)
    }

    fn tick(&mut self, wait: bool, out: &mut Completions) -> io::Result<()> {
        self.sim.tick(wait, out)
    }
}
