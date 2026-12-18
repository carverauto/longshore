// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A multipart upload explored. Its course is fixed: begin (with
//! checksums), store two parts at once, then complete with the whole
//! object's checksum or, when the explorer says so or a part failed,
//! abort. With each request the server's answer is drawn: as it should
//! be, or, at most so often, slow down, the connection closed before the
//! request is carried out, or after it (the response lost). The network's
//! faults and the order of completions are the explorer's too.
//!
//! The properties, judged as each operation ends: it ends once, within
//! its attempts; a part is stored with the checksum of its bytes; an
//! upload reported complete is the two parts, in order, on the server; one
//! reported aborted leaves no object. At the end every operation has
//! ended, and no upload is left on the server but those a lost answer to
//! the begin left behind, as the store documents.

use crate::creds_world::MS;
use crate::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use crate::setup::{store, turn};
use longshore_common::digest::Digest;
use longshore_common::digest::Digester;
use longshore_common::io::{BufId, Completions, Io};
use longshore_http_client::server::{Behavior, Server};
use longshore_s3::multipart::{write_manifest, Part, UploadId};
use longshore_s3::s3::{Checksum, Done, Outcome, S3};
use longshore_sim::choose::{Chooser, Kind};
use longshore_sim::{Faults, SimIo};

pub const KEEPS: &str = "the upload keeps its promises at every call and at the end";
const INVARIANTS: [&str; 1] = [KEEPS];

pub const COMPLETED: &str = "an upload was completed";
pub const ABORTED: &str = "an upload was aborted";
pub const RETRIED: &str = "a request of the upload was retried";
const CASES: [&str; 3] = [COMPLETED, ABORTED, RETRIED];

const KEY: &str = "m";
/// Where the parts lie; the manifest is written over the first once both
/// are stored.
const BODIES: [BufId; 2] = [BufId::new(9), BufId::new(10)];
const LENS: [u32; 2] = [100, 60];
const NETWORK: Faults = Faults::NONE
    .with_reset(20_000)
    .with_short_send(200_000)
    .with_partial_recv(200_000);
/// The server's answers to draw from: the first as it should be.
const ANSWERS: [Behavior; 4] = [
    Behavior::Normal,
    Behavior::Status(503),
    Behavior::CloseBeforeResponse,
    Behavior::ApplyThenClose,
];

/// The bytes of part `i` (0 or 1).
fn bytes(i: usize) -> Vec<u8> {
    (0..LENS[i])
        .map(|k| (k as u8).wrapping_mul(53) ^ (0x3c + i as u8))
        .collect()
}

/// The operations of an upload, by token.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Begin,
    Part(u8),
    Complete,
    Abort,
}

/// An exploration of one upload, with at most `bad_max` answers not as
/// they should be, within `bounds`.
#[derive(Clone)]
pub struct Uploads {
    bounds: Bounds,
    bad_max: u32,
    attempts_max: u32,
    cases: &'static [&'static str],
}

impl Uploads {
    pub fn new(bad_max: u32, bounds: Bounds) -> Uploads {
        Uploads {
            // Begin, the parts, the end, and the judging of it.
            bounds: bounds.depth(5),
            bad_max,
            attempts_max: 2,
            cases: &CASES,
        }
    }
}

pub struct World {
    io: SimIo,
    s3: S3,
    server: Server,
    out: Completions,
    submitted: Vec<Op>,
    done: Vec<Done>,
    upload: Option<UploadId>,
    bad: u32,
    attempts_max: u32,
    broken: Option<String>,
    ended: bool,
}

impl World {
    /// What happened: the operations, how each ended, and what broke.
    pub fn report(&self) -> (Vec<Op>, Vec<Done>, Option<&str>) {
        (
            self.submitted.clone(),
            self.done.clone(),
            self.broken.as_deref(),
        )
    }

    /// The server's answer to the next request, drawn.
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
        let submitted = match op {
            Op::Begin => self.s3.multipart_begin(&mut self.io, token, KEY, true),
            Op::Part(i) => {
                let upload = self.upload.ok_or("a part without an upload")?;
                let i = usize::from(i);
                self.io.buf(BODIES[i])[..LENS[i] as usize].copy_from_slice(&bytes(i));
                let number = i as u32 + 1;
                let len = LENS[i];
                self.s3.multipart_store_part(
                    &mut self.io,
                    token,
                    KEY,
                    &upload,
                    number,
                    BODIES[i],
                    len,
                    Checksum::Compute,
                )
            }
            Op::Complete => {
                let upload = self.upload.ok_or("a completion without an upload")?;
                let mut parts = [None; 2];
                for (i, part) in parts.iter_mut().enumerate() {
                    if let Some(Outcome::PartStored { tag, checksum }) =
                        self.outcome(Op::Part(i as u8))
                    {
                        *part = Some(Part::new(
                            i as u32 + 1,
                            tag,
                            checksum.map(longshore_crc::crc64_header_value),
                        ));
                    }
                }
                let parts = parts.map(|p| p.ok_or("a completion with a part missing"));
                let parts = [parts[0]?, parts[1]?];
                let len = write_manifest(self.io.buf(BODIES[0]), &parts)
                    .ok_or("the manifest does not fit")? as u32;
                let object = [bytes(0), bytes(1)].concat();
                let crc = longshore_crc::crc64_nvme(&object);
                self.s3.multipart_complete(
                    &mut self.io,
                    token,
                    KEY,
                    &upload,
                    BODIES[0],
                    len,
                    Some(crc),
                )
            }
            Op::Abort => {
                let upload = self.upload.ok_or("an abort without an upload")?;
                self.s3.multipart_abort(&mut self.io, token, KEY, &upload)
            }
        };
        submitted.map_err(|e| format!("{op:?} refused: {e:?}"))?;
        self.submitted.push(op);
        Ok(())
    }

    /// How `op` ended, if it has.
    fn outcome(&self, op: Op) -> Option<Outcome> {
        let t = self.submitted.iter().position(|o| *o == op)? as u64;
        self.done
            .iter()
            .find(|d| d.token() == t)
            .map(|d| d.outcome())
    }

    /// Time until every operation submitted has ended, each judged.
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

    /// An operation's end, judged.
    fn ended(&mut self, d: &Done) -> Result<(), String> {
        let op = *self
            .submitted
            .get(d.token() as usize)
            .ok_or_else(|| format!("{d:?} for no operation"))?;
        if self.done.iter().any(|e| e.token() == d.token()) {
            return Err(format!("{d:?} ended twice"));
        }
        if d.attempts() > self.attempts_max {
            return Err(format!(
                "{d:?} took more than {} attempts",
                self.attempts_max
            ));
        }
        let held = self.server.object(&format!("/{KEY}")).map(<[u8]>::to_vec);
        match (op, d.outcome()) {
            (Op::Begin, Outcome::Begun { upload }) => self.upload = Some(upload),
            (Op::Part(i), Outcome::PartStored { checksum, .. }) => {
                let crc = longshore_crc::crc64_nvme(&bytes(usize::from(i)));
                if checksum != Some(crc) {
                    return Err(format!("{d:?}: part {i} stored with checksum {checksum:?}"));
                }
            }
            (Op::Complete, Outcome::Stored) => {
                if held != Some([bytes(0), bytes(1)].concat()) {
                    return Err(format!("{d:?}: completed, and the server holds {held:?}"));
                }
            }
            (Op::Abort, Outcome::Aborted) if held.is_some() => {
                return Err(format!("{d:?}: aborted, and the server holds an object"));
            }
            (Op::Begin | Op::Part(_) | Op::Complete | Op::Abort, _) => {}
        }
        Ok(())
    }

    /// At the end: no upload left on the server but those the begin's lost
    /// answers left behind, and the one this run began if it did not end
    /// it.
    fn judge(&self) -> Result<(), String> {
        let begin = self.done.first().ok_or("no begin")?;
        let ended = self.done.len() == 4
            && matches!(self.done[3].outcome(), Outcome::Stored | Outcome::Aborted);
        // Every attempt of a begin may have opened an upload whose answer
        // was lost; of one that ended begun, the last is this run's.
        let begun = self.upload.is_some();
        let behind = begin.attempts() as usize - usize::from(begun);
        let allowed = behind + usize::from(begun && !ended);
        let left = self.server.uploads_in_progress();
        if left > allowed {
            return Err(format!(
                "{left} uploads left on the server, {allowed} allowed: {:?}",
                self.done
            ));
        }
        Ok(())
    }
}

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for Uploads {}

impl Scenario for Uploads {
    type World = World;

    fn build(&self, chooser: Chooser) -> World {
        let (mut io, s3, server, _) = store(chooser, self.attempts_max, true);
        io.set_faults(NETWORK);
        World {
            io,
            s3,
            server,
            out: Completions::new(16),
            submitted: Vec::new(),
            done: Vec::new(),
            upload: None,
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
            0 => Some(w.submit(Op::Begin, self.bad_max)),
            1 if w.upload.is_some() => Some(
                w.submit(Op::Part(0), self.bad_max)
                    .and_then(|()| w.submit(Op::Part(1), self.bad_max)),
            ),
            3 => {
                let stored = (0..2)
                    .all(|i| matches!(w.outcome(Op::Part(i)), Some(Outcome::PartStored { .. })));
                let complete = stored && w.io.chooser_mut().below(Kind::Act, 2) == 0;
                let op = if complete { Op::Complete } else { Op::Abort };
                Some(w.submit(op, self.bad_max))
            }
            _ => None,
        };
        let outcome = match next {
            Some(submitted) => submitted.and_then(|()| w.settle()),
            None => w.judge().map(|()| w.ended = true),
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
            submitted,
            done,
            upload,
            bad,
            // Fixed when the world is built.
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
        d.add(&(upload, bad, broken.is_some(), ended));
        into.add(&d.digest());
    }

    fn seen(&self, w: &World) -> Seen {
        let mut seen = Seen::new().settled(w.ended);
        if w.broken.is_some() {
            seen = seen.broken(0);
        }
        let last = (w.done.len() == 4).then(|| (w.submitted[3], w.done[3].outcome()));
        let reached = [
            last == Some((Op::Complete, Outcome::Stored)),
            last == Some((Op::Abort, Outcome::Aborted)),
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
#[path = "multipart_tests.rs"]
mod tests;
