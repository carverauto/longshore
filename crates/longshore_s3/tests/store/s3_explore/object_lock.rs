// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Object Lock explored under network faults and lost/transient answers.
//!
//! Sequence: `GetObjectLockConfiguration`, `Put` (`COMPLIANCE` + `Checksum::Compute`),
//! `PutObjectRetention` attempting to clear retention with `bypass_governance = true`,
//! `EraseVersion` attempting to delete with `bypass_governance = true`, and `Get`
//! verifying payload bytes and Object Lock response headers.
//!
//! Properties judged after every operation and at the end: every operation ends
//! once within its attempt limit; a `COMPLIANCE`-locked object is never deleted,
//! cleared, or corrupted regardless of `ApplyThenClose`, `Status(503)`, or
//! network faults.

use crate::creds_world::MS;
use crate::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use crate::setup::{store, turn};
use longshore_common::digest::{Digest, Digester};
use longshore_common::io::{BufId, Completions, Io};
use longshore_http_client::server::{Behavior, Server};
use longshore_s3::multipart::Fixed;
use longshore_s3::object_lock::{
    write_retention, ObjectLock, ObjectLockConfiguration, ObjectLockMode, Retention,
};
use longshore_s3::report::{End, Expect, Limit, Put, VersionId};
use longshore_s3::s3::{Done, Outcome, S3};
use longshore_sim::choose::{Chooser, Kind};
use longshore_sim::{Faults, SimIo};

pub const HOLDS: &str = "COMPLIANCE Object Lock holds under faults and misbehavior";
const INVARIANTS: [&str; 1] = [HOLDS];

pub const STORED: &str = "COMPLIANCE object stored";
pub const REFUSED: &str = "COMPLIANCE mutation and delete refused with 403";
pub const VERIFIED: &str = "COMPLIANCE object fetched with exact lock headers";
pub const RETRIED: &str = "an Object Lock operation was retried";
const CASES: [&str; 4] = [STORED, REFUSED, VERIFIED, RETRIED];

const KEY: &str = "worm";
const TX_BUF: BufId = BufId::new(9);
const RX_BUF: BufId = BufId::new(10);
const LEN: u32 = 100;
const NETWORK: Faults = Faults::NONE
    .with_reset(20_000)
    .with_short_send(200_000)
    .with_partial_recv(200_000);
const ANSWERS: [Behavior; 4] = [
    Behavior::Normal,
    Behavior::Status(503),
    Behavior::CloseBeforeResponse,
    Behavior::ApplyThenClose,
];

fn payload() -> Vec<u8> {
    (0..LEN)
        .map(|k| (k as u8).wrapping_mul(37) ^ 0xa5)
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    GetConfig,
    PutCompliance,
    ClearRetention,
    EraseVersion,
    GetVerify,
}

#[derive(Clone)]
pub struct ObjectLocks {
    bounds: Bounds,
    faults: Faults,
    bad_max: u32,
    attempts_max: u32,
    cases: &'static [&'static str],
}

impl ObjectLocks {
    pub fn new(bad_max: u32, bounds: Bounds) -> ObjectLocks {
        ObjectLocks {
            bounds: bounds.depth(6),
            faults: NETWORK,
            bad_max,
            attempts_max: 2,
            cases: &CASES,
        }
    }

    pub fn with_faults(mut self, faults: Faults) -> Self {
        self.faults = faults;
        self
    }
}

pub struct World {
    io: SimIo,
    s3: S3,
    server: Server,
    out: Completions,
    retain_until: u64,
    submitted: Vec<Op>,
    done: Vec<Done>,
    version: Option<VersionId>,
    bad: u32,
    attempts_max: u32,
    broken: Option<String>,
    ended: bool,
}

impl World {
    pub fn report(&self) -> (Vec<Op>, Vec<Done>, Option<&str>) {
        (
            self.submitted.clone(),
            self.done.clone(),
            self.broken.as_deref(),
        )
    }

    fn answer(&mut self, bad_max: u32) {
        let n = if self.bad < bad_max { ANSWERS.len() } else { 1 };
        let a = self.io.chooser_mut().below(Kind::Act, n as u64) as usize;
        if a != 0 {
            self.bad += 1;
            self.server.script(ANSWERS[a]);
        }
    }

    fn submit(&mut self, op: Op, bad_max: u32) -> Result<(), String> {
        self.answer(bad_max);
        let token = self.submitted.len() as u64;
        let limit = Limit::new(self.attempts_max, None);
        let submitted = match op {
            Op::GetConfig => {
                self.s3
                    .get_object_lock_configuration(&mut self.io, token, RX_BUF, limit)
            }
            Op::PutCompliance => {
                self.io.buf(TX_BUF)[..LEN as usize].copy_from_slice(&payload());
                let lock = ObjectLock::new().with_retention(Retention::new(
                    ObjectLockMode::Compliance,
                    self.retain_until,
                ));
                let put = Put::default().with_object_lock(lock);
                self.s3
                    .put(&mut self.io, token, KEY, TX_BUF, LEN, &put, limit)
            }
            Op::ClearRetention => {
                let len =
                    write_retention(self.io.buf(TX_BUF), None).ok_or("retention xml fits")? as u32;
                let ver = self.version;
                self.s3.put_object_retention(
                    &mut self.io,
                    token,
                    KEY,
                    ver.as_ref(),
                    TX_BUF,
                    len,
                    true,
                    limit,
                )
            }
            Op::EraseVersion => {
                let ver = self.version;
                self.s3
                    .erase_version(&mut self.io, token, KEY, ver.as_ref(), true, limit)
            }
            Op::GetVerify => {
                let expect = Expect::default().with_version(self.version);
                self.s3
                    .get(&mut self.io, token, KEY, None, &expect, RX_BUF, limit)
            }
        };
        submitted.map_err(|e| format!("{op:?} refused: {e:?}"))?;
        self.submitted.push(op);
        Ok(())
    }

    fn settle(&mut self) -> Result<(), String> {
        let until = self.io.now_ns() + 5_000 * MS;
        while self.done.len() < self.submitted.len() && self.io.now_ns() < until {
            turn(&mut self.io, &mut self.s3, &mut self.server, &mut self.out)?;
            while let Some(d) = self.s3.poll() {
                self.ended(&d)?;
                self.done.push(d);
            }
        }
        if self.done.len() < self.submitted.len() {
            return Err(format!(
                "{:?} never ended",
                &self.submitted[self.done.len()..]
            ));
        }
        Ok(())
    }

    fn ended(&mut self, d: &Done) -> Result<(), String> {
        let op = *self
            .submitted
            .get(d.token() as usize)
            .ok_or_else(|| format!("{d:?} for no operation"))?;
        if self.done.iter().any(|e| e.token() == d.token()) {
            return Err(format!("{d:?} ended twice"));
        }
        if d.attempts() > self.attempts_max {
            return Err(format!("{d:?} exceeded attempts {}", self.attempts_max));
        }
        let Outcome::Report(report) = d.outcome() else {
            return Err(format!("{op:?} did not return Outcome::Report: {d:?}"));
        };
        let held = self.server.object(&format!("/{KEY}")).map(<[u8]>::to_vec);
        self.judge_op(op, &report, held.as_deref())
    }

    fn judge_op(
        &mut self,
        op: Op,
        report: &longshore_s3::report::Report,
        held: Option<&[u8]>,
    ) -> Result<(), String> {
        match (op, report.end()) {
            (Op::GetConfig, End::Answered(a)) if a.status() == 200 => {
                let xml = &self.io.buf(RX_BUF)[..a.body_len() as usize];
                let cfg = ObjectLockConfiguration::parse(xml)
                    .map_err(|e| format!("GetConfig parse failed: {e:?}"))?;
                if !cfg.is_enabled() {
                    return Err("GetConfig parsed enabled=false".into());
                }
            }
            (Op::GetConfig, End::Answered(a)) if a.status() != 503 => {
                return Err(format!("GetConfig unexpected status {}", a.status()));
            }
            (Op::PutCompliance, End::Answered(a)) if a.status() == 200 => {
                if held != Some(&payload()[..]) {
                    return Err(format!("PutCompliance 200, server holds {held:?}"));
                }
                if a.object_lock_mode().is_some() || a.object_lock_retain_until().is_some() {
                    return Err("Put response fabricated Object Lock headers".into());
                }
                self.version = a.version().or_else(|| Fixed::new(b"sim-v1"));
            }
            (Op::PutCompliance, End::Answered(a)) if a.status() != 503 => {
                return Err(format!("PutCompliance unexpected status {}", a.status()));
            }
            (Op::PutCompliance, _) if held.is_some() => {
                if held != Some(&payload()[..]) {
                    return Err("COMPLIANCE object corrupted after lost/failed Put".into());
                }
                self.version = Fixed::new(b"sim-v1");
            }
            (Op::ClearRetention, End::Answered(a)) if !matches!(a.status(), 403 | 503) => {
                return Err(format!("ClearRetention on COMPLIANCE got {}", a.status()));
            }
            (Op::EraseVersion, End::Answered(a)) if !matches!(a.status(), 403 | 503) => {
                return Err(format!("EraseVersion on COMPLIANCE got {}", a.status()));
            }
            (Op::GetVerify, End::Answered(a)) if a.status() == 200 => {
                let got = &self.io.buf(RX_BUF)[..a.body_len() as usize];
                if got != payload() {
                    return Err("GetVerify payload mismatch".into());
                }
                if a.object_lock_mode() != Some(ObjectLockMode::Compliance)
                    || a.object_lock_retain_until() != Some(self.retain_until)
                    || a.verified() != Some(true)
                    || a.malformed()
                {
                    return Err(format!("GetVerify unexpected answer: {a:?}"));
                }
            }
            (Op::GetVerify, End::Answered(a)) if a.status() != 503 => {
                return Err(format!("GetVerify unexpected status {}", a.status()));
            }
            _ => {}
        }
        if self.version.is_some() && held != Some(&payload()[..]) {
            return Err(format!("COMPLIANCE object lost or corrupted after {op:?}"));
        }
        Ok(())
    }

    fn judge_end(&self) -> Result<(), String> {
        if self.version.is_some() {
            let held = self.server.object(&format!("/{KEY}"));
            if held != Some(&payload()[..]) {
                return Err("COMPLIANCE object missing or corrupted at end".into());
            }
        }
        Ok(())
    }

    fn outcome(&self, op: Op) -> Option<Outcome> {
        let t = self.submitted.iter().position(|o| *o == op)? as u64;
        self.done
            .iter()
            .find(|d| d.token() == t)
            .map(|d| d.outcome())
    }
}

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for ObjectLocks {}

impl Scenario for ObjectLocks {
    type World = World;

    fn build(&self, chooser: Chooser) -> World {
        let (mut io, s3, mut server, _) = store(chooser, self.attempts_max, true);
        server.enable_object_lock(None);
        io.set_faults(self.faults);
        let retain_until = io.unix_secs() + 3600;
        World {
            io,
            s3,
            server,
            out: Completions::new(16),
            retain_until,
            submitted: Vec::new(),
            done: Vec::new(),
            version: None,
            bad: 0,
            attempts_max: self.attempts_max,
            broken: None,
            ended: false,
        }
    }

    fn chooser<'r>(&self, w: &'r World) -> &'r Chooser {
        w.io.chooser()
    }

    fn chooser_mut<'r>(&self, w: &'r mut World) -> &'r mut Chooser {
        w.io.chooser_mut()
    }

    /// Longshore's objects have no equality: two worlds that reach one
    /// digest are compared by what they do next.
    fn same(&self, _: &World, _: &World) -> Option<bool> {
        None
    }

    fn step(&self, w: &mut World) -> Stepped {
        let next = match w.submitted.len() {
            0 => Some(w.submit(Op::GetConfig, self.bad_max)),
            1 => Some(w.submit(Op::PutCompliance, self.bad_max)),
            2 if w.version.is_some() => Some(w.submit(Op::ClearRetention, self.bad_max)),
            3 if w.version.is_some() => Some(w.submit(Op::EraseVersion, self.bad_max)),
            4 if w.version.is_some() => Some(w.submit(Op::GetVerify, self.bad_max)),
            _ => None,
        };
        let outcome = match next {
            Some(submitted) => submitted.and_then(|()| w.settle()),
            None => w.judge_end().map(|()| w.ended = true),
        };
        match outcome {
            Ok(()) if w.ended => Stepped::Ended,
            Ok(()) => Stepped::Going,
            Err(why) => {
                w.broken = Some(why);
                Stepped::Ended
            }
        }
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, w: &World, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        let World {
            io,
            s3,
            server,
            out,
            retain_until,
            submitted,
            done,
            version,
            bad,
            attempts_max: _,
            broken,
            ended,
        } = w;
        io.digest_except(&[], d);
        s3.digest(d);
        server.digest(d);
        out.digest(d);
        d.add(submitted);
        d.add(done);
        d.add(&(retain_until, version, bad, broken.is_some(), ended));
        into.add(&d.digest());
    }

    fn seen(&self, w: &World) -> Seen {
        let mut seen = Seen::new().settled(w.ended);
        if w.broken.is_some() {
            seen = seen.broken(0);
        }
        let is_403 = |op| {
            matches!(
                w.outcome(op),
                Some(Outcome::Report(r)) if matches!(r.end(), End::Answered(a) if a.status() == 403)
            )
        };
        let is_200 = |op| {
            matches!(
                w.outcome(op),
                Some(Outcome::Report(r)) if matches!(r.end(), End::Answered(a) if a.status() == 200)
            )
        };
        let reached = [
            w.version.is_some(),
            is_403(Op::ClearRetention) && is_403(Op::EraseVersion),
            is_200(Op::GetVerify),
            w.done.iter().any(|d| d.attempts() > 1),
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
#[path = "object_lock_tests.rs"]
mod tests;
