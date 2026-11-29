// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Where the simulator's random decisions come from.
//!
//! Every draw the simulator makes goes through a [`Chooser`]: whether a
//! fault fires ([`Chooser::chance`]) and which of several outcomes happens
//! ([`Chooser::below`]). A [`Chooser::seeded`] chooser draws from [`Prng`]
//! exactly as the simulator always has, so a seed gives the same run as
//! before. A [`Chooser::scripted`] one takes its answers from a list, which
//! lets a model checker try every answer to every decision in turn.

use crate::sim::prng::Prng;

/// A fault the simulator may inject, named so a scripted chooser can tell
/// them apart and a fault budget can count them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fault {
    /// A connect is refused.
    ConnectRefused,
    /// A connection is reset.
    Reset,
    /// A send moves fewer bytes than asked.
    ShortSend,
    /// A receive returns fewer bytes than are waiting.
    PartialRecv,
    /// A bit of a datagram or of bytes read from the disk is flipped.
    BitFlip,
    /// A completion, or a packet on a link, is held back.
    Delay,
    /// A datagram is dropped.
    UdpDrop,
    /// A completion, or a packet on a link, arrives after later ones.
    Reorder,
    /// A zero-copy receive goes through the copy path.
    Copied,
    /// The receive area's ring has no room to report in.
    RingFull,
    /// A packet on a link is lost.
    Loss,
    /// A packet on a link arrives twice.
    Duplicate,
    /// A sync fails.
    SyncFail,
    /// A write is lost and the loss reported.
    LostReported,
    /// A write is lost silently.
    LostSilent,
    /// A write stops at a sector boundary.
    ShortWrite,
    /// A write is torn and the tear reported.
    TornReported,
    /// A write is torn silently.
    TornSilent,
    /// A write lands at another offset.
    Misdirected,
    /// A read fails at a sector.
    ReadError,
    /// A space reservation is refused.
    ReserveRefused,
    /// A hole punch is refused.
    PunchRefused,
    /// The machine loses power: what was not synced may be gone. Drawn by
    /// a driver, not by the simulator.
    PowerLoss,
    /// A fault is placed on the next operation submitted
    /// (`SimIo::place_disk_fault`). Drawn by a driver, not by the
    /// simulator.
    Placed,
}

impl Fault {
    const fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// What a draw among several outcomes decides, which says which answers a
/// scripted chooser tries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Each outcome is its own case, such as which completion comes first:
    /// every answer is tried.
    Pick,
    /// A size, a length of time or a position: the smallest, the middle and
    /// the largest are tried.
    Size,
    /// Only whether the answer is zero matters, as in `below(8) == 0`:
    /// zero and one are tried.
    Odds,
    /// What a driver does next, such as which operation or which file:
    /// every answer is tried, and neither budget is spent, since it is
    /// neither a fault nor a departure from the order of completions.
    Act,
}

/// The decision a scripted chooser was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Asked {
    /// Whether this fault fires; answer 1 fires it.
    Fault(Fault),
    /// Which of several outcomes happens.
    Draw(Kind),
}

/// One decision with more than one answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Decision {
    asked: Asked,
    answers: u16,
}

impl Decision {
    /// What was asked.
    pub fn asked(self) -> Asked {
        self.asked
    }

    /// How many answers it had: answers are `0..answers`.
    pub fn answers(self) -> u16 {
        self.answers
    }
}

/// Answers given in order, and what was asked of them.
///
/// A decision is asked only when it has more than one answer: a fault whose
/// rate is zero, or one that the budget no longer allows, is answered
/// "no" without being asked, and so is a draw with one outcome. When the
/// list runs out, the first decision beyond it is kept as
/// [`next`](Script::next), every later decision is answered 0, and the run
/// is [overrun](Script::overrun): what it does from there on is not meant
/// to be used.
#[derive(Clone, Debug)]
pub struct Script {
    answers: Box<[u16]>,
    at: usize,
    asked: Vec<Decision>,
    next: Option<Decision>,
    budget: u32,
    free: u32,
    beyond: Option<Prng>,
    past: u64,
    orders: Option<u32>,
}

impl Script {
    /// A script that gives `answers` in order and lets at most `budget`
    /// faults fire. Allocates here, once.
    pub fn new(answers: &[u16], budget: u32) -> Script {
        Script {
            answers: answers.into(),
            at: 0,
            asked: Vec::with_capacity(answers.len()),
            next: None,
            budget,
            free: 0,
            beyond: None,
            past: 0,
            orders: None,
        }
    }

    /// At most `n` picks answered other than the first: every run with up
    /// to `n` departures from the first order, as a preemption bound does
    /// for threads. Once they are spent, a pick is answered 0 without being
    /// asked.
    #[must_use]
    pub fn orders(mut self, n: u32) -> Script {
        self.orders = Some(n);
        self
    }

    /// How many departures from the first order are left; `None` when
    /// unbounded.
    pub fn orders_left(&self) -> Option<u32> {
        self.orders
    }

    /// Past the end of the list, answer from the sequence `seed` gives,
    /// each answer uniform among the decision's answers, instead of
    /// stopping. Nothing past the end is recorded and the run is not
    /// overrun. Two runs that ask the same decisions get the same answers;
    /// two that ask different ones soon part.
    #[must_use]
    pub fn beyond(mut self, seed: u64) -> Script {
        self.beyond = Some(Prng::new(seed));
        self
    }

    /// How many decisions were answered past the end of the list.
    pub fn past(&self) -> u64 {
        self.past
    }

    /// Let `fault` fire without spending the budget. Every fault spends it
    /// to start with, reordering and delays included: a script that may
    /// hold back a completion without limit can hold the same one back
    /// for ever, as seeded runs avoid by never making it certain.
    #[must_use]
    pub fn free(mut self, fault: Fault) -> Script {
        self.free |= fault.bit();
        self
    }

    /// Every decision asked so far, in order, up to the end of the list.
    pub fn asked(&self) -> &[Decision] {
        &self.asked
    }

    /// The first decision asked after the list ran out.
    pub fn next(&self) -> Option<Decision> {
        self.next
    }

    /// Whether a decision was asked after the list ran out.
    pub fn overrun(&self) -> bool {
        self.next.is_some()
    }

    /// How many answers of the list have been used.
    pub fn used(&self) -> usize {
        self.at
    }

    /// The answers given so far, one for each decision in
    /// [`asked`](Self::asked).
    pub fn given(&self) -> &[u16] {
        &self.answers[..self.at]
    }

    /// How many more faults may fire.
    pub fn budget(&self) -> u32 {
        self.budget
    }

    fn spends(&self, fault: Fault) -> bool {
        self.free & fault.bit() == 0
    }

    /// The answer to `decision`, from the list or, past its end, 0.
    fn take(&mut self, decision: Decision) -> u16 {
        if self.next.is_some() {
            return 0;
        }
        let Some(&answer) = self.answers.get(self.at) else {
            if let Some(rng) = self.beyond.as_mut() {
                self.past += 1;
                return rng.below(u64::from(decision.answers)) as u16;
            }
            self.next = Some(decision);
            return 0;
        };
        assert!(
            answer < decision.answers,
            "answer {answer} at {} is out of range for {decision:?}: the run differs from the one that made the list",
            self.at,
        );
        self.at += 1;
        self.asked.push(decision);
        answer
    }

    fn chance(&mut self, fault: Fault, per_million: u32) -> bool {
        let spends = self.spends(fault);
        if per_million == 0 || (spends && self.budget == 0) {
            return false;
        }
        let fires = self.take(Decision {
            asked: Asked::Fault(fault),
            answers: 2,
        }) == 1;
        if fires && spends {
            self.budget -= 1;
        }
        fires
    }

    fn below(&mut self, kind: Kind, n: u64) -> u64 {
        let (count, value): (u16, fn(u64, u16) -> u64) = match kind {
            Kind::Pick => {
                assert!(
                    n <= u64::from(u16::MAX),
                    "a pick among {n} outcomes is too many to try each"
                );
                (n as u16, |_, i| u64::from(i))
            }
            Kind::Size => (sizes(n), size),
            Kind::Odds => (n.min(2) as u16, |_, i| u64::from(i)),
            Kind::Act => {
                assert!(
                    n <= u64::from(u16::MAX),
                    "an act among {n} outcomes is too many to try each"
                );
                (n as u16, |_, i| u64::from(i))
            }
        };
        if count <= 1 || (kind == Kind::Pick && self.orders == Some(0)) {
            return 0;
        }
        let i = self.take(Decision {
            asked: Asked::Draw(kind),
            answers: count,
        });
        if kind == Kind::Pick && i != 0 {
            if let Some(left) = self.orders.as_mut() {
                *left -= 1;
            }
        }
        value(n, i)
    }
}

/// How many of 0, n / 2 and n - 1 differ: the sizes tried for `n`.
fn sizes(n: u64) -> u16 {
    match n {
        0 | 1 => 1,
        2 => 2,
        _ => 3,
    }
}

/// The `i`th size tried for `n`: 0, then n - 1, then n / 2.
fn size(n: u64, i: u16) -> u64 {
    match i {
        0 => 0,
        1 => n - 1,
        _ => n / 2,
    }
}

/// Where the simulator's random decisions come from. See the
/// [module](self).
#[derive(Clone)]
pub enum Chooser {
    /// Draws from the seeded sequence, exactly as the simulator always has.
    Seeded(Prng),
    /// Takes answers from a list.
    Scripted(Script),
}

/// What of a chooser goes into a digest: what decides its later answers.
/// A seeded chooser's place in its sequence does; a scripted one's place in
/// its list does not, as that is how the state was reached, but the faults
/// it may still let fire do.
impl core::hash::Hash for Chooser {
    fn hash<H: core::hash::Hasher>(&self, h: &mut H) {
        match self {
            Chooser::Seeded(rng) => {
                h.write_u8(0);
                rng.hash(h);
            }
            Chooser::Scripted(s) => {
                h.write_u8(1);
                h.write_u32(s.budget);
                h.write_u32(s.free);
                s.orders.hash(h);
            }
        }
    }
}

impl core::fmt::Debug for Chooser {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Chooser::Seeded(_) => f.write_str("Seeded"),
            Chooser::Scripted(s) => f.debug_tuple("Scripted").field(s).finish(),
        }
    }
}

impl Chooser {
    /// Draws from the sequence `seed` gives.
    pub fn seeded(seed: u64) -> Chooser {
        Chooser::Seeded(Prng::new(seed))
    }

    /// Takes answers from `script`.
    pub fn scripted(script: Script) -> Chooser {
        Chooser::Scripted(script)
    }

    /// The script, when the answers come from one.
    pub fn script(&self) -> Option<&Script> {
        match self {
            Chooser::Seeded(_) => None,
            Chooser::Scripted(s) => Some(s),
        }
    }

    /// Whether `fault`, at `per_million` in a million, fires. Nothing is
    /// drawn or asked when the rate is zero.
    pub fn chance(&mut self, fault: Fault, per_million: u32) -> bool {
        match self {
            Chooser::Seeded(rng) => rng.chance(per_million),
            Chooser::Scripted(s) => s.chance(fault, per_million),
        }
    }

    /// One of `0..n`, for a draw of `kind`. `n` must be non-zero.
    pub fn below(&mut self, kind: Kind, n: u64) -> u64 {
        match self {
            Chooser::Seeded(rng) => rng.below(n),
            Chooser::Scripted(s) => s.below(kind, n),
        }
    }
}
