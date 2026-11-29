// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The store, the in-tree server and a credentials file on one simulated
//! `Io`. A run makes a few calls, each drawn from the exploration's
//! palette: an operation on one of two keys (store, fetch, erase), letting
//! time pass until an operation ends, or an operator's move (the
//! credentials file rewritten with a new key; that key allowed at the
//! server; the old one is never revoked). With each operation the server's
//! answer to the next request is drawn: as it should be, or, at most so
//! often, slow down, a server error, or the connection closed.
//!
//! The properties, judged after every call: every operation ends exactly
//! once; one reported stored is what the server holds; bytes reported
//! fetched are the server's; no operation takes more attempts than
//! allowed; no caller's request is refused for its signature (the store
//! signs with a new key only once the server has accepted it). At the end
//! every operation has ended.

use crate::creds_world::{
    file, limits, ADDR, BUF, CONNS, CREDS_BUF, CREDS_TOKEN, HEARTBEAT, KEY_A, KEY_B, MS, REREAD_MS,
    TX,
};
use crate::explore::{Bounds, Scenario, Seen, Stepped};
use longshore_common::io::{BufId, Completions, FileId, Io, Op, Sock, Token};
use longshore_common::sim::choose::{Chooser, Kind};
use longshore_common::sim::digest::Digester;
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::client;
use longshore_http_client::server::{self, Behavior, Server};
use longshore_s3::creds::Credentials;
use longshore_s3::s3::{
    Checksum, Config, CredentialsFile, Done, Endpoint, Fatal, Outcome, Validate, S3,
};
use std::net::SocketAddr;

pub const HOLDS: &str = "the store keeps its promises at every call and at the end";
const INVARIANTS: [&str; 1] = [HOLDS];

pub const STORED: &str = "an object was stored";
pub const RETRIED: &str = "an operation was retried";
pub const ROTATED: &str = "the store moved to the new key";
pub const FAILED: &str = "an operation failed";
const CASES: [&str; 4] = [STORED, RETRIED, ROTATED, FAILED];

const RX: BufId = BufId::new(10);
const LEN: u32 = 100;
const KEYS: [&str; 2] = ["a", "b"];
/// What the network does wrong: connections reset, short sends, partial
/// receives.
const NETWORK: Faults = Faults::NONE
    .with_reset(20_000)
    .with_short_send(200_000)
    .with_partial_recv(200_000);

/// A call of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Call {
    Store,
    Fetch,
    Erase,
    /// Let time pass until an operation ends, or a while.
    Settle,
    /// The operator rewrites the credentials file with the new key.
    Rotate,
    /// The operator allows the new key at the server.
    Allow,
}

/// Operations and time.
pub const OPERATIONS: [Call; 4] = [Call::Store, Call::Fetch, Call::Erase, Call::Settle];
/// The same, with the operator moving to a new key.
pub const ROTATION: [Call; 4] = [Call::Store, Call::Settle, Call::Rotate, Call::Allow];

/// The server's answers to draw from: the first as it should be.
const ANSWERS: [Behavior; 4] = [
    Behavior::Normal,
    Behavior::Status(503),
    Behavior::Status(500),
    Behavior::CloseBeforeResponse,
];

/// An exploration of `calls` calls drawn from `palette`, with at most
/// `ops_max` operations and `bad_max` answers that are not as they should
/// be, within `bounds`.
#[derive(Clone)]
pub struct Stores {
    bounds: Bounds,
    palette: &'static [Call],
    calls: usize,
    ops_max: usize,
    bad_max: u32,
    attempts_max: u32,
    cases: &'static [&'static str],
}

impl Stores {
    pub fn new(palette: &'static [Call], calls: usize, bounds: Bounds) -> Stores {
        Stores {
            bounds: bounds.steps(calls as u32 + 2),
            palette,
            calls,
            ops_max: 2,
            bad_max: 1,
            // The store's limit: two, so that one answer not as it should
            // be and one fault use it up.
            attempts_max: 2,
            cases: &[],
        }
    }

    /// At most `n` operations in a run.
    pub fn ops_max(mut self, n: usize) -> Stores {
        self.ops_max = n;
        self
    }

    /// At most `n` of the server's answers not as they should be.
    pub fn bad_max(mut self, n: u32) -> Stores {
        self.bad_max = n;
        self
    }

    /// Require these cases to be reached.
    pub fn cases(mut self, cases: &'static [&'static str]) -> Stores {
        self.cases = cases;
        self
    }
}

/// An operation submitted: its call and key.
#[derive(Clone, Copy, Debug, Hash)]
struct Submitted {
    call: Call,
    key: usize,
}

/// One run, and how it went.
pub struct World {
    io: SimIo,
    s3: S3,
    server: Server,
    out: Completions,
    creds: FileId,
    submitted: Vec<Submitted>,
    done: Vec<Done>,
    bad: u32,
    attempts_max: u32,
    rotated: bool,
    allowed: bool,
    calls: usize,
    broken: Option<String>,
    ended: bool,
}

impl World {
    /// What broke, if anything did.
    pub fn broken(&self) -> Option<&str> {
        self.broken.as_deref()
    }

    fn new(chooser: Chooser, attempts_max: u32) -> World {
        let mut io = SimIo::with_chooser(limits(BUF), 1, Faults::NONE, chooser);
        let mut server = Server::new(
            server::ServerConfig::builder(Sock::new(0), CONNS, 1 + CONNS, CONNS, BUF, 2 << 40)
                .head_max(2048)
                .objects_max(4)
                .build()
                .expect("server config"),
        );
        let _: SocketAddr = server.start(&mut io, ADDR).expect("server starts");
        server.allow_access_keys(&[KEY_A]);
        let creds = io
            .register_file("/etc/store/credentials")
            .expect("credentials file");
        let http = client::ClientConfig::builder(CONNS, 1, 0, BUF, 1 << 40)
            .head_max(2048)
            .max_age_ns(60_000 * MS)
            .max_requests(1000)
            .request_timeout_ns(1_000 * MS)
            .zero_copy_min(4096)
            .build()
            .expect("client config");
        let file = CredentialsFile::new(
            creds,
            CREDS_BUF,
            REREAD_MS * MS,
            CREDS_TOKEN,
            Validate::List(longshore_s3::s3::KeyPrefix::EMPTY),
        );
        let mut s3 = S3::new(
            Config::new(
                longshore_s3::s3::Vendor::S3,
                "bucket.objects.test".into(),
                "us-test-1".into(),
                Credentials::new(KEY_A, &format!("secret-for-{KEY_A}")).expect("credentials"),
                http,
                Endpoint::Fixed(ADDR),
            )
            .with_bucket_in_path(None)
            .with_port(80)
            .with_credentials_file(Some(file))
            .with_requests_max(4)
            .with_attempts_max(attempts_max)
            .with_backoff_ns(50 * MS)
            .with_backoff_max_ns(400 * MS)
            .with_require_checksums(false),
        );
        s3.start(&mut io);
        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
            .expect("heartbeat");
        for (i, b) in io.buf(TX)[..LEN as usize].iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(29) ^ 0x5a;
        }
        World {
            io,
            s3,
            server,
            out: Completions::new(16),
            creds,
            submitted: Vec::new(),
            done: Vec::new(),
            bad: 0,
            attempts_max,
            rotated: false,
            allowed: false,
            calls: 0,
            broken: None,
            ended: false,
        }
    }

    /// One tick of the backend, its completions routed, and what ended
    /// judged.
    fn tick(&mut self) -> Result<(), String> {
        self.io
            .tick(true, &mut self.out)
            .map_err(|e| format!("tick: {e:?}"))?;
        while let Some(c) = self.out.pop() {
            if c.token().get() == HEARTBEAT {
                self.s3.tick(&mut self.io);
                self.io
                    .submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                    .map_err(|e| format!("heartbeat: {e:?}"))?;
            } else if !self.s3.on_completion(&mut self.io, c)
                && !self.server.on_completion(&mut self.io, c)
            {
                return Err(format!("unrouted completion {c:?}"));
            }
        }
        while let Some(d) = self.s3.poll() {
            self.ended(&d)?;
            self.done.push(d);
        }
        Ok(())
    }

    /// An operation's end, judged.
    fn ended(&mut self, d: &Done) -> Result<(), String> {
        let t = d.token() as usize;
        let Some(op) = self.submitted.get(t) else {
            return Err(format!("{d:?} for no operation"));
        };
        if self.done.iter().any(|e| e.token() == d.token()) {
            return Err(format!("{d:?} ended twice"));
        }
        if d.attempts() > self.attempts_max {
            return Err(format!(
                "{d:?} took more than {} attempts",
                self.attempts_max
            ));
        }
        let op = *op;
        // Every store writes the same bytes, so what the server holds and
        // what a fetch returns are those bytes or nothing, whatever the
        // order of operations on a key.
        let sent = self.io.buf(TX)[..LEN as usize].to_vec();
        let held = self
            .server
            .object(&format!("/{}", KEYS[op.key]))
            .map(<[u8]>::to_vec);
        let erased = self
            .submitted
            .iter()
            .any(|o| o.key == op.key && o.call == Call::Erase);
        match (op.call, d.outcome()) {
            (Call::Store, Outcome::Stored) if !erased && held.as_deref() != Some(&sent[..]) => {
                return Err(format!("{d:?}: stored, and the server holds {held:?}"));
            }
            (Call::Fetch, Outcome::Fetched { len, .. }) => {
                if self.io.buf(RX)[..len as usize] != sent[..] {
                    return Err(format!("{d:?}: fetched other bytes than were stored"));
                }
            }
            (_, Outcome::Fatal(Fatal::Status(403))) => {
                return Err(format!(
                    "{d:?}: a caller's request refused for its signature"
                ));
            }
            _ => {}
        }
        Ok(())
    }
}

/// The next call, drawn from `palette` among those still open.
fn draw(w: &mut World, s: &Stores) -> Call {
    let ops = w.submitted.len();
    let mut open = [Call::Settle; 6];
    let mut n = 0;
    for &c in s.palette {
        let left = match c {
            Call::Store | Call::Fetch | Call::Erase => ops < s.ops_max,
            Call::Rotate => !w.rotated,
            Call::Allow => !w.allowed,
            Call::Settle => true,
        };
        if left {
            open[n] = c;
            n += 1;
        }
    }
    open[w.io.chooser_mut().below(Kind::Act, n as u64) as usize]
}

/// Make `call`; an operation draws the server's answer to the next
/// request with it.
fn call(w: &mut World, s: &Stores, call: Call) -> Result<(), String> {
    match call {
        Call::Store | Call::Fetch | Call::Erase => {
            let key = w.io.chooser_mut().below(Kind::Act, 2) as usize;
            let bad_left = w.bad < s.bad_max;
            let answers = if bad_left { ANSWERS.len() } else { 1 };
            let answer = w.io.chooser_mut().below(Kind::Act, answers as u64) as usize;
            if answer != 0 {
                w.bad += 1;
                w.server.script(ANSWERS[answer]);
            }
            let token = w.submitted.len() as u64;
            let k = KEYS[key];
            let submitted = match call {
                Call::Store => w.s3.store(&mut w.io, token, k, TX, LEN, Checksum::None),
                Call::Fetch => w.s3.fetch(&mut w.io, token, k, None, RX),
                Call::Erase | Call::Settle | Call::Rotate | Call::Allow => {
                    w.s3.erase(&mut w.io, token, k)
                }
            };
            submitted.map_err(|e| format!("{call:?} refused: {e:?}"))?;
            w.submitted.push(Submitted { call, key });
            Ok(())
        }
        Call::Settle => {
            let (ended, until) = (w.done.len(), w.io.now_ns() + 300 * MS);
            while w.done.len() == ended && w.io.now_ns() < until {
                w.tick()?;
            }
            Ok(())
        }
        Call::Rotate => {
            w.rotated = true;
            let creds = w.creds;
            w.io.set_file(creds, Some(file(KEY_B).as_bytes()));
            Ok(())
        }
        Call::Allow => {
            w.allowed = true;
            w.server.allow_access_keys(&[KEY_A, KEY_B]);
            Ok(())
        }
    }
}

/// The end of a run: time until every operation has ended.
fn finish(w: &mut World) -> Result<(), String> {
    let until = w.io.now_ns() + 5_000 * MS;
    while w.done.len() < w.submitted.len() && w.io.now_ns() < until {
        w.tick()?;
    }
    if w.done.len() < w.submitted.len() {
        return Err(format!(
            "{} of {} operations never ended",
            w.submitted.len() - w.done.len(),
            w.submitted.len()
        ));
    }
    Ok(())
}

impl Scenario for Stores {
    type Run = World;

    fn build(&self, chooser: Chooser) -> World {
        let mut w = World::new(chooser, self.attempts_max);
        // On once the world is up: what the network does wrong, at most as
        // often as the bounds allow.
        w.io.set_faults(NETWORK);
        w
    }

    fn chooser<'r>(&self, w: &'r World) -> &'r Chooser {
        w.io.chooser()
    }

    fn step(&self, w: &mut World) -> Stepped {
        let last = w.calls == self.calls;
        let outcome = if last {
            finish(w)
        } else {
            let c = draw(w, self);
            call(w, self, c)
        };
        w.calls += 1;
        match outcome {
            Ok(()) if last => {
                w.ended = true;
                Stepped::Ended
            }
            Ok(()) => Stepped::Going,
            Err(why) => {
                w.broken = Some(why);
                Stepped::Ended
            }
        }
    }

    fn digest(&self, w: &World, d: &mut Digester) {
        let World {
            io,
            s3,
            server,
            out,
            // Fixed when the world is built.
            creds: _,
            submitted,
            done,
            bad,
            // Fixed when the world is built.
            attempts_max: _,
            rotated,
            allowed,
            calls,
            broken,
            ended,
        } = w;
        io.digest_except(&[], d);
        d.add(s3);
        d.add(server);
        d.add(out);
        d.add(submitted);
        d.add(done);
        d.add(&(bad, rotated, allowed, calls, broken.is_some(), ended));
    }

    fn seen(&self, w: &World) -> Seen {
        let mut seen = Seen::new().settled(w.ended);
        if w.broken.is_some() {
            seen = seen.broken(0);
        }
        let reached = [
            w.done.iter().any(|d| d.outcome() == Outcome::Stored),
            w.done.iter().any(|d| d.attempts() > 1),
            w.s3.access_key() == KEY_B,
            w.done
                .iter()
                .any(|d| matches!(d.outcome(), Outcome::Fatal(_))),
        ];
        for (i, name) in CASES.iter().enumerate() {
            if let (true, Some(at)) = (reached[i], self.cases.iter().position(|c| c == name)) {
                seen = seen.reached(at);
            }
        }
        seen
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

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
