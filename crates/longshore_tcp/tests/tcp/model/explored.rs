// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The model of `Net` explored over plain connections: every decision of a
//! short run (which call, on which side, with which length; the faults of
//! the campaign and where they fall) answered in every way the bounds
//! allow, with the model's own checks judged after every step and at the
//! end.
//!
//! Every run starts alike, with no decision asked: the server listens, the
//! client connects in the exploration's receive mode, and the backend turns
//! until each side holds its connection. The campaign's faults are on from
//! then on. What follows is drawn from the exploration's palette of calls,
//! each with its arguments from a short table (the model's frame lengths,
//! one or two connections), not from raw words.

use crate::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use crate::model::drive::{Run, Stats, LENGTHS};
use crate::model::received::Paged;
use crate::model::steps::{Kind, Step};
use crate::model::world::{explored_world, Campaign};
use longshore_common::digest::Digest;
use longshore_common::digest::Digester;
use longshore_sim::choose::{Chooser, Kind as Draw};
use std::panic::{self, AssertUnwindSafe};

pub const HOLDS: &str = "what a caller relies on holds at every step and at the end";
const INVARIANTS: [&str; 1] = [HOLDS];

pub const RECEIVED: &str = "a frame was received";
pub const HELD: &str = "a frame was held";
pub const ENDED: &str = "a connection ended";
const CASES: [&str; 3] = [RECEIVED, HELD, ENDED];

/// The receive modes, as the model's option bits choose them.
pub const RING: u32 = 0;
pub const DIRECT: u32 = 1;
pub const PAGES: u32 = 0x41;

/// A frame moving: sent, turned through the backend, pulled and released.
pub const DELIVERY: [Kind; 5] = [
    Kind::Turn,
    Kind::Send,
    Kind::PullEvents,
    Kind::PullFrames,
    Kind::Release,
];
/// Connections ending while frames move.
pub const ENDINGS: [Kind; 5] = [
    Kind::Turn,
    Kind::Send,
    Kind::PullEvents,
    Kind::Close,
    Kind::Shutdown,
];

/// An exploration of `ops` calls drawn from `palette`, of `campaign`, on a
/// connection receiving in mode `rx`, within `bounds`.
#[derive(Clone)]
pub struct Nets {
    bounds: Bounds,
    campaign: Campaign,
    ops: usize,
    rx: u32,
    palette: &'static [Kind],
    sends_max: u32,
    tls: bool,
    cases: &'static [&'static str],
}

impl Nets {
    pub fn new(
        campaign: Campaign,
        rx: u32,
        palette: &'static [Kind],
        ops: usize,
        bounds: Bounds,
    ) -> Nets {
        Nets {
            bounds: bounds.depth(ops as u32 + 2),
            campaign,
            ops,
            rx,
            palette,
            sends_max: u32::MAX,
            tls: false,
            cases: &[],
        }
    }

    /// Connections secured by seeded handshakes.
    #[cfg(feature = "seeded-tls")]
    pub fn tls(mut self) -> Nets {
        self.tls = true;
        self
    }

    /// At most `n` frames sent in a run: once they are, the calls left turn
    /// the backend, pull and release.
    pub fn sends_max(mut self, n: u32) -> Nets {
        self.sends_max = n;
        self
    }

    /// Require these cases to be reached.
    pub fn cases(mut self, cases: &'static [&'static str]) -> Nets {
        self.cases = cases;
        self
    }

    /// Whether a run's world can be kept in the explorer's arena: not over
    /// TLS, where each handshake holds AWS-LC's own memory.
    pub fn in_arena(&self) -> bool {
        !self.tls
    }
}

/// One run, and how it went.
pub struct Explored {
    run: Run,
    done: usize,
    broken: Option<String>,
    ended: bool,
}

impl Explored {
    /// What broke, if anything did.
    pub fn broken(&self) -> Option<&str> {
        self.broken.as_deref()
    }
}

/// The run as every exploration starts it: the server listening, the
/// client connected in mode `rx`, each side holding its connection.
fn begun(campaign: Campaign, rx: u32, tls: bool, chooser: Chooser) -> Result<Run, String> {
    let mut run = Run {
        w: explored_world(chooser, tls),
        tls,
        flips: false,
        drained: None,
        sides: Default::default(),
        senders: Vec::new(),
        stats: Stats::default(),
        resets: campaign.breaks(1),
        trace: false,
        ended: Vec::new(),
        pages: Paged::new(),
    };
    let call = |kind, server, a| Step {
        kind,
        server,
        a,
        b: 0,
    };
    run.step(call(Kind::Listen, true, rx))?;
    run.step(call(Kind::Connect, false, rx))?;
    for _ in 0..64 {
        if run.sides.iter().all(|s| !s.handles.is_empty()) {
            campaign.faults_on(&mut run.w);
            return Ok(run);
        }
        run.step(call(Kind::Turn, false, 0))?;
        run.step(call(Kind::PullEvents, true, 3))?;
        run.step(call(Kind::PullEvents, false, 3))?;
    }
    Err("the connection was never made".to_string())
}

/// The next call, drawn from `palette`: its side, and its arguments from
/// the kind's short table.
fn draw(run: &mut Run, palette: &[Kind], sends_max: u32) -> Step {
    let sent: u32 = run.senders.iter().map(|s| s.own).sum();
    let mut kinds = [Kind::Turn; 8];
    let mut n = 0;
    for k in palette
        .iter()
        .filter(|k| **k != Kind::Send || sent < sends_max)
    {
        kinds[n] = *k;
        n += 1;
    }
    let ch = run.w.io().chooser_mut();
    let kind = kinds[ch.below(Draw::Act, n as u64) as usize];
    let sided = !matches!(
        kind,
        Kind::Turn | Kind::Connect | Kind::Listen | Kind::CloseListener
    );
    let server = sided && ch.below(Draw::Act, 2) == 1;
    let (a, b) = match kind {
        Kind::Send => (0, ch.below(Draw::Act, LENGTHS.len() as u64) as u32),
        // As many as there are: four events, four frames.
        Kind::PullEvents => (3, 0),
        Kind::PullFrames => (0, 3),
        Kind::Turn
        | Kind::Connect
        | Kind::Listen
        | Kind::Close
        | Kind::CloseListener
        | Kind::Shutdown
        | Kind::Release => (0, 0),
    };
    Step { kind, server, a, b }
}

// SAFETY: a world over plain connections is built and stepped on its
// thread alone, holds what it allocates and static data, and nothing
// outside it keeps a pointer into it; `chooser`, `digest`, `same` and
// `seen` change nothing. A world over TLS is not (`Nets::in_arena`), and
// is explored by replay instead.
unsafe impl KeptInArena for Nets {}

impl Scenario for Nets {
    type World = Explored;

    fn build(&self, chooser: Chooser) -> Explored {
        let (run, broken) = match begun(self.campaign, self.rx, self.tls, chooser) {
            Ok(run) => (run, None),
            Err(why) => panic!("the start of every exploration failed: {why}"),
        };
        Explored {
            run,
            done: 0,
            broken,
            ended: false,
        }
    }

    fn chooser<'r>(&self, e: &'r Explored) -> &'r Chooser {
        e.run.w.backend().chooser()
    }

    fn chooser_mut<'r>(&self, e: &'r mut Explored) -> &'r mut Chooser {
        e.run.w.io().chooser_mut()
    }

    /// Longshore's objects have no equality: two worlds that reach one
    /// digest are compared by what they do next.
    fn same(&self, _: &Explored, _: &Explored) -> Option<bool> {
        None
    }

    fn step(&self, e: &mut Explored) -> Stepped {
        let (ops, palette, sends_max) = (self.ops, self.palette, self.sends_max);
        let r = &mut e.run;
        let last = e.done == ops;
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            if last {
                r.finish()?;
                return r.pages_at_rest();
            }
            let step = draw(r, palette, sends_max);
            r.step(step)?;
            r.pages_hold()
        }));
        e.done += 1;
        let why = match outcome {
            Ok(Ok(())) if last => {
                e.ended = true;
                return Stepped::Ended;
            }
            Ok(Ok(())) => return Stepped::Going,
            Ok(Err(why)) => why,
            Err(p) => p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_string()))
                .unwrap_or_default(),
        };
        e.broken = Some(why);
        Stepped::Ended
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, e: &Explored, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        let Run {
            w,
            tls,
            flips,
            drained,
            sides,
            senders,
            // Counts for reports.
            stats: _,
            resets,
            trace: _,
            ended,
            pages,
        } = &e.run;
        w.digest(d);
        d.add(tls);
        d.add(flips);
        d.add(drained);
        d.add(sides);
        d.add(senders);
        d.add(resets);
        d.add(ended);
        pages.digest(d);
        d.add(&e.done);
        d.add(&e.broken.is_some());
        d.add(&e.ended);
        into.add(&d.digest());
    }

    fn seen(&self, e: &Explored) -> Seen {
        let r = &e.run;
        let mut seen = Seen::new().settled(e.ended);
        if e.broken.is_some() {
            seen = seen.broken(0);
        }
        let got = |h: &crate::model::book::Handle| h.got > 0;
        let reached = [
            r.sides.iter().any(|s| s.handles.iter().any(got)) || r.ended.iter().any(|x| x.got > 0),
            r.sides.iter().any(|s| !s.held.is_empty()),
            !r.ended.is_empty(),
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
#[path = "explored/tests.rs"]
mod tests;
