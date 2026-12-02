// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Two fronts built alike: on one a client asks the origin itself, on the
//! other the same client asks through the cache. Each request goes to
//! both, so the origin holds the same objects in both; what the client
//! receives and what the origin hears are then held side by side.
//!
//! What the origin hears is read through its request check
//! ([`longshore_http_client::server::Server::verify_requests`]), which
//! here accepts every request and keeps its head: no hook of its own.

use crate::front::{split, Front, Plan};
use crate::rig::{ADDR, ORIGIN_ADDR};
use longshore_http_client::head::Fields;
use longshore_http_client::server::Behavior;
use std::cell::RefCell;

thread_local! {
    /// Every request head an origin of this thread heard, in order.
    static HEARD: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) };
}

/// The origin's request check: it keeps the head and accepts.
fn hear(_method: &[u8], _target: &[u8], head: &[u8], _fields: &Fields) -> bool {
    HEARD.with(|h| h.borrow_mut().push(head.to_vec()));
    true
}

/// The heads heard since the last call.
fn heard() -> Vec<Vec<u8>> {
    HEARD.with(|h| core::mem::take(&mut *h.borrow_mut()))
}

/// One request as a client of S3 makes it: `target` is the key and its
/// query (`""` and a query for the bucket), `headers` whole lines.
#[derive(Clone, Copy)]
pub struct Ask<'a> {
    pub method: &'a str,
    pub target: &'a str,
    pub headers: &'a str,
    pub body: &'a [u8],
}

impl<'a> Ask<'a> {
    /// A GET of `target` with `headers`.
    pub const fn get(target: &'a str, headers: &'a str) -> Ask<'a> {
        Ask::of("GET", target, headers, b"")
    }

    /// A HEAD of `target` with `headers`.
    pub const fn head(target: &'a str, headers: &'a str) -> Ask<'a> {
        Ask::of("HEAD", target, headers, b"")
    }

    pub const fn of(method: &'a str, target: &'a str, headers: &'a str, body: &'a [u8]) -> Ask<'a> {
        Ask {
            method,
            target,
            headers,
            body,
        }
    }

    /// The request on the wire, the bucket addressed by `host` and `at`.
    fn bytes(&self, host: &str, at: &str) -> Vec<u8> {
        let length = if self.body.is_empty() && !matches!(self.method, "PUT" | "POST") {
            String::new()
        } else {
            format!("Content-Length: {}\r\n", self.body.len())
        };
        // Each request is its connection's last: the origin has few.
        let head = format!(
            "{} {at}{} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{length}{}\r\n",
            self.method, self.target, self.headers
        );
        [head.as_bytes(), self.body].concat()
    }

    /// As sent to the origin, its bucket the host's first label.
    pub fn to_origin(self) -> Vec<u8> {
        self.bytes("bucket.objects.test", "/")
    }

    /// As sent to the cache, its bucket the path's first segment.
    pub fn to_cache(self) -> Vec<u8> {
        self.bytes("cache.test", "/bucket/")
    }
}

/// An answer read off the wire.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Answer {
    pub status: u16,
    /// Every header line, in order, its name in lower case.
    pub lines: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Answer {
    /// What `wire` says; status 0 and the bytes as the body if it holds
    /// no whole head (the connection ended first).
    fn read(wire: &[u8]) -> Answer {
        if !wire.windows(4).any(|w| w == b"\r\n\r\n") {
            return Answer {
                status: 0,
                lines: Vec::new(),
                body: wire.to_vec(),
            };
        }
        let (head, body) = split(wire);
        let mut rows = head.split("\r\n");
        let status_line = rows.next().unwrap_or_default();
        let status = status_line
            .split(' ')
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("a status line: {status_line}"));
        let lines = rows
            .filter_map(|l| l.split_once(':'))
            .map(|(n, v)| (n.to_ascii_lowercase(), v.trim().to_string()))
            .collect();
        Answer {
            status,
            lines,
            body: body.to_vec(),
        }
    }

    /// The value of the first line named `name` (lower case).
    pub fn line(&self, name: &str) -> Option<&str> {
        self.lines
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// What one request gave on both sides.
pub struct Pair {
    pub direct: Answer,
    pub cached: Answer,
    /// What the origin heard of the client's request, and of the cache's
    /// relay of it (the last head of the same method and key), if any.
    pub heard_direct: Option<Vec<u8>>,
    pub heard_cached: Option<Vec<u8>>,
    /// Every head the origin heard while the cache answered.
    pub heard_all: Vec<Vec<u8>>,
}

/// The modes of a twin's cache: `imm/` kept `immutable`, `val/` under
/// `validate`, and `raw/`, under no rule, relayed.
pub const MODES: &str = "0:imm/ immutable\n0:val/ validate\n";
/// The three, as a key begins.
pub const PREFIXES: [&str; 3] = ["imm/", "val/", "raw/"];
/// Clients on each side: one a request.
const PEERS: u32 = 64;

/// Twin fronts whose caches hold objects in memory, under [`MODES`].
pub fn in_memory() -> Twin {
    let mut plan = Plan::new(PEERS, 8);
    plan.modes = Some(MODES);
    Twin::new(plan, false)
}

/// The same with two chunks of memory and a disk tier behind them.
pub fn on_disk() -> Twin {
    let mut plan = Plan::new(PEERS, 2);
    plan.store = plan.store.with_disk(8, 1);
    plan.modes = Some(MODES);
    Twin::new(plan, true)
}

/// Two fronts alike, `direct`'s clients asking its origin, `cached`'s
/// asking through its cache; `used` counts the clients each has used.
pub struct Twin {
    pub direct: Front,
    pub cached: Front,
    pub used: (usize, usize),
}

impl Twin {
    /// Two fronts of `plan`, their origins heard; with `disk`, once their
    /// disk tiers are ready.
    pub fn new(plan: Plan, disk: bool) -> Twin {
        let _: Vec<Vec<u8>> = heard();
        let mut direct = Front::new(plan);
        let mut cached = Front::new(plan);
        direct.server.verify_requests(hear);
        cached.server.verify_requests(hear);
        if disk {
            direct.disk_ready();
            cached.disk_ready();
        }
        Twin {
            direct,
            cached,
            used: (0, 0),
        }
    }

    /// Store `body` at `key` at both origins, around the cache, by a PUT
    /// of `headers`: the origin's answer.
    pub fn seed(&mut self, key: &str, headers: &str, body: &[u8]) -> Answer {
        let ask = Ask::of("PUT", key, headers, body);
        let one = self.origin_only(0, &ask);
        let two = self.origin_only(1, &ask);
        assert_eq!(one.status, two.status);
        assert!(one.status == 200, "seeding {key}: {one:?}");
        one
    }

    /// `ask` at the origin of side `side` (0 direct, 1 cached), around
    /// the cache.
    pub fn origin_only(&mut self, side: usize, ask: &Ask<'_>) -> Answer {
        let at = if side == 0 { self.used.0 } else { self.used.1 };
        let f = if side == 0 {
            &mut self.direct
        } else {
            &mut self.cached
        };
        let answer = exchange(f, at, ORIGIN_ADDR, &ask.to_origin());
        if side == 0 {
            self.used.0 += 1;
        } else {
            self.used.1 += 1;
        }
        let _: Vec<Vec<u8>> = heard();
        answer
    }

    /// `ask` sent to the origin on one side and through the cache on the
    /// other.
    pub fn both(&mut self, ask: &Ask<'_>) -> Pair {
        self.pair(ask, ask)
    }

    /// `direct` sent to the origin on one side, and `cached` through the
    /// cache on the other: an answer S3 gives to one request that the
    /// in-tree origin gives only to another of the same meaning.
    pub fn pair(&mut self, direct: &Ask<'_>, cached: &Ask<'_>) -> Pair {
        let _: Vec<Vec<u8>> = heard();
        let wire = direct.to_origin();
        let answered = exchange(&mut self.direct, self.used.0, ORIGIN_ADDR, &wire);
        self.used.0 += 1;
        let heard_direct = heard().pop();
        let ask = cached;
        let through = exchange(&mut self.cached, self.used.1, ADDR, &ask.to_cache());
        self.used.1 += 1;
        let heard_all = heard();
        let heard_cached = same_request(&heard_all, ask).cloned();
        Pair {
            direct: answered,
            cached: through,
            heard_direct,
            heard_cached,
            heard_all,
        }
    }
}

impl Twin {
    /// Have both origins treat their next request as `b`.
    pub fn script(&mut self, b: Behavior) {
        self.direct.server.script(b);
        self.cached.server.script(b);
    }

    /// Have both origins keep a version of every object.
    pub fn versioned(mut self) -> Twin {
        self.direct.server.keep_versions();
        self.cached.server.keep_versions();
        self
    }

    /// The cache's hits so far, from memory and from disk.
    pub fn hits(&self) -> (u64, u64) {
        let counts = self.cached.cache.counts();
        (counts.memory_hits(), counts.disk_hits())
    }
}

/// An origin that answers with exactly `text`, S3's lines and all, and
/// closes.
pub fn raw(text: &str) -> Behavior {
    Behavior::Raw(Box::leak(text.as_bytes().to_vec().into_boxed_slice()))
}

/// The last of `heads` of the method and key of `ask`.
fn same_request<'h>(heads: &'h [Vec<u8>], ask: &Ask<'_>) -> Option<&'h Vec<u8>> {
    let path = ask.target.split('?').next().unwrap_or_default();
    let want = format!("{} /{path}", ask.method);
    heads.iter().rev().find(|h| {
        let line = h.split(|b| *b == b'\r').next().unwrap_or_default();
        let line = String::from_utf8_lossy(line);
        line.starts_with(&want) && line[want.len()..].starts_with(['?', ' '])
    })
}

/// Client `at` of `f` sends `request` to `addr` and reads what comes until
/// a second of the backend's time has passed.
fn exchange(f: &mut Front, at: usize, addr: std::net::SocketAddr, request: &[u8]) -> Answer {
    assert!(at < f.peers.len(), "a twin's clients are all used");
    f.peers[at].start(&mut f.io, addr, request, 1 << 20);
    f.wait(1_000_000_000);
    Answer::read(&f.received(at))
}
