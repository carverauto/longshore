// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The world of one run: the real mailbox, the futures of its callers, the
//! reference beside it, and the step that makes one call on both.

use crate::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use crate::reference::checks::{CASES, PROPERTIES};
use crate::reference::{
    answer_of, call_msg, plain_msg, raw_msg, slot_of, Got, Op, Reference, Refused, Ret, CALLERS,
    CAPACITY, CLOSED, SLOTS, TAG,
};
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use longshore_common::digest::Digest;
use longshore_common::digest::Digester;
use longshore_common::io::Token;
use longshore_mailbox::{
    mailbox_parked, CallFuture, Config, Receiver, Recv, Sender, SlotWaiter, TryRecv, TrySendError,
};
use longshore_sim::choose::{Chooser, Kind};

pub const SAME: &str = "the real mailbox returns what the reference returns";
const INVARIANTS: [&str; 6] = [
    SAME,
    PROPERTIES[0],
    PROPERTIES[1],
    PROPERTIES[2],
    PROPERTIES[3],
    PROPERTIES[4],
];

type Build = Box<dyn FnOnce(u32) -> u32 + Send>;
type Call = Pin<Box<CallFuture<'static, u32, u32, Build>>>;

/// The scenario: its bounds, and whether its cases must be reached.
#[derive(Clone, Copy)]
pub struct Calls {
    bounds: Bounds,
    cases: bool,
}

impl Calls {
    pub fn new(bounds: Bounds) -> Calls {
        Calls {
            bounds,
            cases: true,
        }
    }

    /// Without coverage cases: for a run that stops at its first failure.
    pub fn without_cases(mut self) -> Calls {
        self.cases = false;
        self
    }
}

/// One run. The callers' futures borrow the sender, which is boxed so that
/// it does not move; they are declared first so that they are dropped
/// before it.
pub struct World {
    futures: [Option<Call>; CALLERS],
    raw: SlotWaiter,
    raw_slot: Option<u32>,
    chooser: Chooser,
    reference: Reference,
    differs: bool,
    rx: Receiver<u32, u32>,
    tx: Box<Sender<u32, u32>>,
}

impl World {
    fn new(chooser: Chooser) -> World {
        let (tx, rx) = mailbox_parked::<u32, u32>(Config::new(CAPACITY, SLOTS, 3, Token::new(1)));
        World {
            futures: [None, None],
            raw: SlotWaiter::new(),
            raw_slot: None,
            chooser,
            reference: Reference::new(),
            differs: false,
            rx,
            tx: Box::new(tx),
        }
    }

    fn sender(&self) -> &'static Sender<u32, u32> {
        // SAFETY: the sender is boxed and never moved out of its box, and
        // every future that borrows it is a field declared before it, so
        // dropped first.
        unsafe { &*core::ptr::from_ref::<Sender<u32, u32>>(&self.tx) }
    }

    fn poll(&mut self, c: usize) -> Ret {
        let mut cx = Context::from_waker(Waker::noop());
        let future = self.futures[c].as_mut().expect("a live future");
        match future.as_mut().poll(&mut cx) {
            Poll::Pending => Ret::Pending,
            Poll::Ready(a) => {
                self.futures[c] = None;
                Ret::Ready(a)
            }
        }
    }

    /// The raw caller's `op` on the real mailbox.
    fn real_raw(&mut self, op: Op) -> Ret {
        let mut cx = Context::from_waker(Waker::noop());
        let tx = self.sender();
        let sent = |r: Result<(), TrySendError<u32>>| {
            Ret::Sent(r.map_err(|e| match e {
                TrySendError::Full(_) => Refused::Full,
                TrySendError::Closed(_) => Refused::Closed,
            }))
        };
        match op {
            Op::RawTake => match self.raw.poll_one(tx.pool(), || !tx.is_closed(), &mut cx) {
                Poll::Pending => Ret::Pending,
                Poll::Ready(slot) => {
                    self.raw_slot = slot;
                    Ret::Slot(slot)
                }
            },
            Op::RawSend => {
                let slot = self.raw_slot.expect("a held slot");
                sent(tx.send_slot(slot, Some(TAG), raw_msg(slot)))
            }
            Op::RawGive => {
                tx.pool().give(self.raw_slot.take().expect("a held slot"));
                Ret::Unit
            }
            Op::RawPoll => match tx.poll_answer(self.raw_slot.expect("a sent slot"), &mut cx) {
                Poll::Pending => Ret::Pending,
                Poll::Ready(a) => Ret::Ready(a),
            },
            Op::RawDetach => Ret::Detached(tx.detach(self.raw_slot.take().expect("a sent slot"))),
            Op::Call(_)
            | Op::Poll(_)
            | Op::Drop(_)
            | Op::TrySend(_)
            | Op::Stop
            | Op::TryRecv
            | Op::Answer(_)
            | Op::BeginClose
            | Op::FinishClose => unreachable!("not the raw caller's"),
        }
    }

    /// `op` on the real mailbox: what it returns.
    fn real(&mut self, op: Op) -> Ret {
        let tx = self.sender();
        let sent = |r: Result<(), TrySendError<u32>>| {
            Ret::Sent(r.map_err(|e| match e {
                TrySendError::Full(_) => Refused::Full,
                TrySendError::Closed(_) => Refused::Closed,
            }))
        };
        match op {
            Op::Call(c) => {
                let build: Build = Box::new(move |slot| call_msg(c, slot));
                self.futures[c] = Some(Box::pin(tx.call(build, CLOSED)));
                self.poll(c)
            }
            Op::Poll(c) => self.poll(c),
            Op::Drop(c) => {
                self.futures[c] = None;
                Ret::Unit
            }
            Op::TrySend(c) => sent(tx.try_send(plain_msg(c))),
            Op::Stop => {
                tx.stop();
                Ret::Unit
            }
            Op::RawTake | Op::RawSend | Op::RawGive | Op::RawPoll | Op::RawDetach => {
                self.real_raw(op)
            }
            Op::TryRecv => Ret::Recv(match self.rx.try_recv() {
                TryRecv::Message(m) => Got::Message(m),
                TryRecv::Stop => Got::Stop,
                TryRecv::Empty => Got::Empty,
                TryRecv::Closed => Got::Closed,
            }),
            Op::Answer(msg) => {
                let slot = slot_of(msg).expect("an answered message has a slot");
                Ret::Tag(self.rx.answer(slot, answer_of(msg)))
            }
            Op::BeginClose => {
                let mut items = Vec::new();
                self.rx.begin_close(|item| {
                    items.push(match item {
                        Recv::Message(m) => Got::Message(m),
                        Recv::Stop => Got::Stop,
                        Recv::Closed => Got::Closed,
                    });
                });
                Ret::Items(items)
            }
            Op::FinishClose => {
                let mut tags = Vec::new();
                self.rx.finish_close(|| CLOSED, |tag| tags.push(tag));
                Ret::Tags(tags)
            }
        }
    }
}

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for Calls {}

impl Scenario for Calls {
    type World = World;

    fn build(&self, chooser: Chooser) -> World {
        World::new(chooser)
    }

    fn chooser<'r>(&self, run: &'r World) -> &'r Chooser {
        &run.chooser
    }

    fn chooser_mut<'r>(&self, run: &'r mut World) -> &'r mut Chooser {
        &mut run.chooser
    }

    /// Longshore's objects have no equality: two worlds that reach one
    /// digest are compared by what they do next.
    fn same(&self, _: &World, _: &World) -> Option<bool> {
        None
    }

    /// One call, chosen among those the reference says can be made, on the
    /// real mailbox and on the reference.
    fn step(&self, run: &mut World) -> Stepped {
        let ops = run.reference.enabled();
        if ops.is_empty() || run.reference.ended() {
            return Stepped::Ended;
        }
        let op = ops[run.chooser.below(Kind::Pick, ops.len() as u64) as usize];
        let real = run.real(op);
        let want = run.reference.apply(op);
        if real != want {
            run.differs = true;
        }
        if run.reference.ended() {
            Stepped::Ended
        } else {
            Stepped::Going
        }
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, run: &World, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        // The futures' own stages are the reference's, as long as the two
        // agree; when they do not, the run has already failed.
        run.rx.digest(d);
        d.add(&run.reference);
        d.add(&run.raw_slot);
        d.add(&run.differs);
        into.add(&d.digest());
    }

    fn seen(&self, run: &World) -> Seen {
        let mut seen = Seen::new().settled(run.reference.ended());
        if run.differs {
            seen = seen.broken(0);
        }
        for (i, holds) in run.reference.holds().into_iter().enumerate() {
            if !holds {
                seen = seen.broken(i + 1);
            }
        }
        if self.cases {
            for i in 0..CASES.len() {
                if run.reference.reached(i) {
                    seen = seen.reached(i);
                }
            }
        }
        seen
    }

    fn invariants(&self) -> &'static [&'static str] {
        &INVARIANTS
    }

    fn cases(&self) -> &'static [&'static str] {
        if self.cases {
            &CASES
        } else {
            &[]
        }
    }

    fn bounds(&self) -> Bounds {
        self.bounds
    }
}
