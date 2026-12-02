// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A cache on the fake backend: the test sees each operation the cache
//! submits and says how it completes. The cache's books are checked after
//! every call.

use crate::fake::FakeIo;
use longshore_common::io::{BufId, Completion, Limits, Op, Token};
use longshore_s3_cache::store::{StoreSizes, BLOCK_MIN};
use longshore_s3_cache::{Cache, CacheConfig, CacheSizes};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// The small buffers of a bench: the shortest a cache takes.
pub const HEAD: u32 = 1024;

pub const RECV: u64 = 0;
pub const SEND: u64 = 1;
pub const CLOSE: u64 = 2;
pub const ACCEPT: u64 = 3;

pub const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 9)), 9000);

/// A request with no body, kept alive.
pub const GET: &[u8] = b"GET /bucket/key HTTP/1.1\r\nHost: cache.test\r\n\r\n";

/// The cache's 403 to a bucket it does not know, whole.
pub const DENIED: &str = "HTTP/1.1 403 Forbidden\r\n\
Content-Type: application/xml\r\n\
Content-Length: 111\r\n\
\r\n\
<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<Error><Code>AccessDenied</Code><Message>Access Denied</Message></Error>";

/// The length of [`DENIED`]'s body.
pub const DENIED_BODY: usize = 111;

/// The cache's 400, whole: it always closes.
pub const BAD: &str = "HTTP/1.1 400 Bad Request\r\n\
Content-Type: application/xml\r\n\
Content-Length: 126\r\n\
Connection: close\r\n\
\r\n\
<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<Error><Code>BadRequest</Code><Message>The request could not be read.</Message></Error>";

/// `DENIED` with `Connection: close`.
pub fn denied_closing() -> String {
    DENIED.replacen("\r\n\r\n", "\r\nConnection: close\r\n\r\n", 1)
}

/// A cache of `conns` connections, a store of two chunks and no origin.
pub fn sizes(conns: u32) -> CacheSizes {
    CacheSizes::new(conns, StoreSizes::new(2, 4).with_block(BLOCK_MIN))
}

pub struct Bench {
    pub io: FakeIo,
    pub cache: Cache,
    pub cfg: CacheConfig,
    /// How many of the backend's operations the test has looked at.
    pub seen: usize,
    /// The operations submitted and not completed.
    pub in_flight: Vec<(u64, Op)>,
}

impl Bench {
    /// A cache of `conns` connections, alone on its backend, tokens from 0.
    pub fn new(conns: u32) -> Bench {
        Bench::over(Limits::BASE.with_small_buffer_size(HEAD), sizes(conns))
    }

    /// A cache of `sizes` planned on top of `base`.
    pub fn over(base: Limits, sizes: CacheSizes) -> Bench {
        let (limits, cfg) = CacheConfig::plan(base, sizes).expect("a plan");
        Bench {
            io: FakeIo::new(limits),
            cache: Cache::new(cfg, &limits, Vec::new()).expect("a cache"),
            cfg,
            seen: 0,
            in_flight: Vec::new(),
        }
    }

    /// Listening, with its first accept in flight and looked at.
    pub fn listening(conns: u32) -> Bench {
        let mut b = Bench::new(conns);
        assert_eq!(b.cache.listen(&mut b.io, ADDR).expect("listens"), ADDR);
        let _: Vec<Op> = b.ops();
        b
    }

    /// Listening, with a connection accepted into slot 0, its receive in
    /// flight, and everything so far looked at.
    pub fn connected(conns: u32) -> Bench {
        let mut b = Bench::listening(conns);
        assert!(b.feed(b.listener(), ACCEPT, 0));
        let _: Vec<Op> = b.ops();
        b
    }

    /// The listener's slot: the one behind the connections'.
    pub fn listener(&self) -> u32 {
        self.cfg.conns()
    }

    pub fn token(&self, slot: u32, kind: u64) -> u64 {
        self.cfg.token_base() + u64::from(slot) * 32 + kind
    }

    /// The operations submitted since the last look, in order, but for
    /// the cache's timer (`timing` has those).
    pub fn ops(&mut self) -> Vec<Op> {
        let new = &self.io.submitted[self.seen..];
        self.in_flight
            .extend(new.iter().map(|(t, op)| (t.get(), *op)));
        self.seen = self.io.submitted.len();
        let timer = |op: &&Op| !matches!(op, Op::Timeout { .. });
        new.iter()
            .map(|(_, op)| op)
            .filter(timer)
            .copied()
            .collect()
    }

    /// The cache's timers submitted so far, all told.
    pub fn timing(&self) -> usize {
        let timer = |(_, op): &&(Token, Op)| matches!(op, Op::Timeout { .. });
        self.io.submitted.iter().filter(timer).count()
    }

    /// The operation in flight under `kind` of `slot`.
    pub fn flying(&mut self, slot: u32, kind: u64) -> Option<Op> {
        let _: Vec<Op> = self.ops();
        let token = self.token(slot, kind);
        self.in_flight
            .iter()
            .find(|(t, _)| *t == token)
            .map(|(_, op)| *op)
    }

    /// Complete `kind` of `slot` with `result`, and check the books.
    pub fn feed(&mut self, slot: u32, kind: u64, result: i32) -> bool {
        let token = self.token(slot, kind);
        self.feed_token(token, result)
    }

    pub fn feed_token(&mut self, token: u64, result: i32) -> bool {
        self.feed_more(token, result, false)
    }

    /// Complete the operation of `token` with `result`, saying that more
    /// completions follow if `more`, and check the books.
    pub fn feed_more(&mut self, token: u64, result: i32, more: bool) -> bool {
        let _: Vec<Op> = self.ops();
        if let Some(at) = self.in_flight.iter().position(|(t, _)| *t == token) {
            if !more {
                let _: (u64, Op) = self.in_flight.remove(at);
            }
        }
        let c = Completion::new(Token::new(token), result).with_more(more);
        let mine = self.cache.on_completion(&mut self.io, c);
        self.audit();
        mine
    }

    pub fn poll(&mut self, now_ns: u64) {
        self.cache.poll(&mut self.io, now_ns);
        self.audit();
    }

    pub fn audit(&self) {
        if let Err(broken) = self.cache.audit() {
            panic!("the cache's books disagree: {}", broken.what());
        }
    }

    /// Give `bytes` to the receive in flight on `slot`.
    pub fn deliver(&mut self, slot: u32, bytes: &[u8]) {
        let Some(Op::Recv { buf, off, len, .. }) = self.flying(slot, RECV) else {
            panic!("slot {slot} has no receive in flight");
        };
        assert!(
            bytes.len() <= len as usize,
            "more than the receive asked for"
        );
        let at = off as usize;
        self.io_buf(buf)[at..at + bytes.len()].copy_from_slice(bytes);
        assert!(self.feed(slot, RECV, i32::try_from(bytes.len()).unwrap()));
    }

    /// The bytes of the send in flight on `slot`.
    pub fn sending(&mut self, slot: u32) -> Vec<u8> {
        let Some(Op::Send {
            buf,
            off,
            len,
            zero_copy,
            ..
        }) = self.flying(slot, SEND)
        else {
            panic!("slot {slot} has no send in flight");
        };
        assert!(!zero_copy, "an answer of the cache's own is copied");
        self.io_buf(buf)[off as usize..(off + len) as usize].to_vec()
    }

    /// Complete the send in flight on `slot` whole; what it carried.
    pub fn sent(&mut self, slot: u32) -> Vec<u8> {
        let bytes = self.sending(slot);
        assert!(self.feed(slot, SEND, i32::try_from(bytes.len()).unwrap()));
        bytes
    }

    /// One request and its whole answer on `slot`.
    pub fn exchange(&mut self, slot: u32, request: &[u8]) -> String {
        self.deliver(slot, request);
        String::from_utf8(self.sent(slot)).expect("an answer in ASCII")
    }

    /// The index of the first of the cache's small buffers: where the
    /// first receive is asked into.
    pub fn cfg_first_small(&self) -> u32 {
        let recv = self.io.submitted.iter().find_map(|(_, op)| {
            if let Op::Recv { buf, .. } = op {
                Some(buf.get())
            } else {
                None
            }
        });
        // Alone on its backend, the cache's are the first of their class.
        recv.unwrap_or_else(|| self.io.limits.small(0).get())
    }

    pub fn io_buf(&mut self, buf: BufId) -> &mut [u8] {
        use longshore_common::io::Io;
        self.io.buf(buf)
    }
}
