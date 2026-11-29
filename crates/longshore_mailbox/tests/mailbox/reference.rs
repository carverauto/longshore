// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The mailbox's reference: what each call returns when calls run one at a
//! time, written without atomics, locks or a ring. Two callers make calls
//! through `call` futures, a third uses the raw slot API with a tag, and
//! one receiver takes, answers and closes. Ghost fields record what the
//! properties need: what was accepted, refused and taken, the stops
//! delivered, and the tags returned.

use std::collections::VecDeque;

/// Callers with `call` futures; the raw caller comes after them.
pub const CALLERS: usize = 2;
pub const SLOTS: u32 = 2;
pub const CAPACITY: usize = 2;
/// The raw caller's tag.
pub const TAG: u32 = 77;
/// What a call ends with when the mailbox closed under it.
pub const CLOSED: u32 = 999;

/// A call's message: who sent it, and in which slot.
pub fn call_msg(caller: usize, slot: u32) -> u32 {
    100 + 10 * caller as u32 + slot
}

/// The raw caller's message in `slot`.
pub fn raw_msg(slot: u32) -> u32 {
    200 + slot
}

/// The message `caller` sends without a slot.
pub fn plain_msg(caller: usize) -> u32 {
    50 + caller as u32
}

/// What the receiver answers a message with.
pub fn answer_of(msg: u32) -> u32 {
    msg + 1000
}

/// The slot a message was sent in, if it was sent in one.
pub fn slot_of(msg: u32) -> Option<u32> {
    (msg >= 100).then_some(msg % 10)
}

/// Every message the reference can carry, each sent at most once.
const MESSAGES: [u32; 8] = [50, 51, 100, 101, 110, 111, 200, 201];

/// A message's bit in the sets below.
fn bit(msg: u32) -> u16 {
    let i = MESSAGES
        .iter()
        .position(|&m| m == msg)
        .expect("a message of the reference");
    1 << i
}

/// The messages of `set`, in a fixed order.
fn messages(set: u16) -> impl Iterator<Item = u32> {
    MESSAGES
        .into_iter()
        .enumerate()
        .filter(move |(i, _)| set & (1 << i) != 0)
        .map(|(_, m)| m)
}

/// One call on the mailbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    /// A `call` future made and polled once.
    Call(usize),
    /// The future polled again.
    Poll(usize),
    /// The future dropped unfinished.
    Drop(usize),
    /// A message sent without a slot.
    TrySend(usize),
    /// A sender's `stop`.
    Stop,
    /// The raw caller polls for a slot.
    RawTake,
    /// The raw caller sends in its slot, with its tag.
    RawSend,
    /// The raw caller gives its slot back unsent.
    RawGive,
    /// The raw caller polls for its answer.
    RawPoll,
    /// The raw caller detaches from its slot.
    RawDetach,
    /// The receiver's `try_recv`.
    TryRecv,
    /// The receiver answers this message.
    Answer(u32),
    /// The receiver's `begin_close`.
    BeginClose,
    /// The receiver's `finish_close`.
    FinishClose,
}

/// What the receiver got.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Got {
    Message(u32),
    Stop,
    Empty,
    Closed,
}

/// Why a send was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Refused {
    Full,
    Closed,
}

/// What a call returned.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ret {
    Unit,
    Pending,
    Ready(u32),
    /// A slot taken, or `None` when the mailbox closed.
    Slot(Option<u32>),
    Sent(Result<(), Refused>),
    Detached(Option<u32>),
    Recv(Got),
    Tag(Option<u32>),
    Items(Vec<Got>),
    Tags(Vec<u32>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Cell {
    sent: bool,
    answer: Option<u32>,
    tag: Option<u32>,
    detached: bool,
}

/// Where a `call` future is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    /// Not made yet.
    Fresh,
    /// Waiting for a slot.
    Slot,
    /// Holding a slot, its message not yet in the full queue.
    Queued(u32, u32),
    /// Its message sent in this slot.
    Sent(u32),
    /// Answered, closed, or dropped.
    Done,
}

/// Where the raw caller is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Raw {
    Fresh,
    Waiting,
    Held(u32),
    Sent(u32),
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Item {
    Msg(u32),
    Stop,
}

/// The mailbox, one call at a time.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Reference {
    items: VecDeque<Item>,
    count: usize,
    stopped: bool,
    queue_closed: bool,
    is_closed: bool,
    stop_pending: bool,
    stop_seen: bool,
    receiver_closed: bool,
    free: Vec<u32>,
    cells: [Cell; SLOTS as usize],
    calls: [Stage; CALLERS],
    raw: Raw,
    plain_sent: [bool; CALLERS],
    stop_used: bool,
    finished: bool,
    /// Messages received in a slot and not answered yet, as a set: the
    /// order they came in is history, and the receiver may answer them in
    /// any order.
    received: u16,
    // Ghost, as sets of messages and counts: what the properties need, and
    // nothing of the order it happened in, which would keep apart states
    // that behave alike.
    accepted: u16,
    refused: u16,
    taken: u16,
    taken_twice: bool,
    stops: u8,
    after_stop: bool,
    tags: u8,
    tag_early: bool,
    /// The cases the last call reached, one bit each, by index into
    /// `checks::CASES`. Not cumulative: stateright checks a `sometimes`
    /// property on every state, so the state after a call is enough.
    last: u8,
}

#[path = "reference/apply.rs"]
mod apply;
#[path = "reference/checks.rs"]
pub mod checks;

impl Default for Reference {
    fn default() -> Self {
        Self::new()
    }
}

impl Reference {
    /// A mailbox just built.
    pub fn new() -> Reference {
        Reference {
            items: VecDeque::new(),
            count: 0,
            stopped: false,
            queue_closed: false,
            is_closed: false,
            stop_pending: false,
            stop_seen: false,
            receiver_closed: false,
            free: (0..SLOTS).rev().collect(),
            cells: [Cell::default(); SLOTS as usize],
            calls: [Stage::Fresh; CALLERS],
            raw: Raw::Fresh,
            plain_sent: [false; CALLERS],
            stop_used: false,
            finished: false,
            received: 0,
            accepted: 0,
            refused: 0,
            taken: 0,
            taken_twice: false,
            stops: 0,
            after_stop: false,
            tags: 0,
            tag_early: false,
            last: 0,
        }
    }

    /// Each call that can be made now, in a fixed order.
    pub fn enabled(&self) -> Vec<Op> {
        let mut ops = Vec::new();
        for c in 0..CALLERS {
            match self.calls[c] {
                Stage::Fresh => ops.push(Op::Call(c)),
                Stage::Slot | Stage::Queued(..) | Stage::Sent(_) => {
                    ops.extend([Op::Poll(c), Op::Drop(c)]);
                }
                Stage::Done => {}
            }
            if !self.plain_sent[c] {
                ops.push(Op::TrySend(c));
            }
        }
        if !self.stop_used {
            ops.push(Op::Stop);
        }
        match self.raw {
            Raw::Fresh | Raw::Waiting => ops.push(Op::RawTake),
            Raw::Held(_) => ops.extend([Op::RawSend, Op::RawGive]),
            Raw::Sent(_) => ops.extend([Op::RawPoll, Op::RawDetach]),
            Raw::Done => {}
        }
        if !self.receiver_closed {
            ops.push(Op::TryRecv);
        }
        if !self.finished {
            ops.extend(messages(self.received).map(Op::Answer));
        }
        if !self.receiver_closed {
            ops.push(Op::BeginClose);
        } else if !self.finished {
            ops.push(Op::FinishClose);
        }
        ops
    }

    /// Whether there is nothing left to do: closed and finished, and no
    /// caller in the middle of a call.
    pub fn ended(&self) -> bool {
        self.finished
            && self
                .calls
                .iter()
                .all(|s| matches!(s, Stage::Fresh | Stage::Done))
            && matches!(self.raw, Raw::Fresh | Raw::Done)
    }

    /// Where each `call` future is.
    pub fn stage(&self, caller: usize) -> Stage {
        self.calls[caller]
    }
}
