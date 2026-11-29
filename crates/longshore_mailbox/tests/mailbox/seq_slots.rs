// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Mailboxes with slots as a sequential spec, for judging `loom` histories:
//! what each call returns when calls run one at a time, on any number of
//! mailboxes. A call that would block answers `WouldBlock`, so the tester
//! places it later.
//!
//! A `call` takes a slot, sends, and later waits, while the receiver takes
//! and answers in between, so no one point can hold all of it. A history
//! records it as two operations that both span the call, on two thread ids:
//! `CallSend`, at which the slot is taken and the message sent (or the call
//! refused as closed), and `CallWait` (or `CallCheck` for one poll), at
//! which the answer is taken. The wait can only come after the send.

use longshore_mailbox::Recv;
use stateright::semantics::SequentialSpec;
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Debug;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry<M> {
    Msg(M),
    Stop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Cell<A> {
    sent: bool,
    answer: Option<A>,
    tag: Option<u32>,
    detached: bool,
}

impl<A> Cell<A> {
    fn idle() -> Self {
        Cell {
            sent: false,
            answer: None,
            tag: None,
            detached: false,
        }
    }
}

/// One mailbox.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Mailbox<M, A> {
    items: VecDeque<Entry<M>>,
    count: usize,
    cap: usize,
    stopped: bool,
    closed: bool,
    stop_pending: bool,
    stop_seen: bool,
    receiver_closed: bool,
    senders: usize,
    free: Vec<u32>,
    cells: Vec<Cell<A>>,
}

/// Where a recorded call stands.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Call<A> {
    Sent(usize, u32),
    Refused(A),
    Done,
}

/// Mailboxes, one call at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slots<M, A> {
    boxes: Vec<Mailbox<M, A>>,
    calls: BTreeMap<usize, Call<A>>,
}

/// One call. `b` is a mailbox, `caller` the thread a recorded call is on.
#[derive(Clone, Debug)]
pub enum SOp<M, A> {
    CloneSender(usize),
    DropSender(usize),
    Stop(usize),
    RecvParked(usize),
    Answer(usize, u32, A),
    /// `SlotWaiter::poll_one`; `open` is false for an `is_open` that is
    /// always true; `blocking` when driven to the end by `block_on`.
    PollOne {
        b: usize,
        blocking: bool,
        open: bool,
    },
    PollTake(usize),
    PollMany {
        boxes: Vec<usize>,
        first: usize,
        take_closed: bool,
    },
    Give(usize, u32),
    SendSlot {
        b: usize,
        slot: u32,
        tag: Option<u32>,
        msg: M,
    },
    Detach(usize, u32),
    PollAnswer {
        b: usize,
        slot: u32,
        blocking: bool,
    },
    /// `Receiver::close`: begin and finish.
    Close(usize, A),
    CallSend {
        caller: usize,
        b: usize,
        build: fn(u32) -> M,
        closed: A,
    },
    CallWait(usize),
    CallCheck(usize),
    CallDrop(usize),
}

/// What a call returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SRet<M: Copy, A> {
    Unit,
    Pending,
    Slot(Option<u32>),
    Taken(u32),
    Many(Option<(usize, u32)>),
    /// `Ok`, or the refusal: `Full` (true) or `Closed`.
    Sent(Result<(), bool>),
    Detached(Option<A>),
    Tag(Option<u32>),
    Got(Recv<M>),
    Answer(A),
    Closed(Vec<Recv<M>>, Vec<u32>),
    WouldBlock,
}

impl<M: Copy, A: Clone> Slots<M, A> {
    /// `n` mailboxes, each of `cap` messages and `slots` slots, each with
    /// one sender.
    pub fn new(n: usize, cap: usize, slots: u32) -> Slots<M, A> {
        let mailbox = Mailbox {
            items: VecDeque::new(),
            count: 0,
            cap,
            stopped: false,
            closed: false,
            stop_pending: false,
            stop_seen: false,
            receiver_closed: false,
            senders: 1,
            free: (0..slots).rev().collect(),
            cells: (0..slots).map(|_| Cell::idle()).collect(),
        };
        Slots {
            boxes: vec![mailbox; n],
            calls: BTreeMap::new(),
        }
    }
}

#[path = "seq_slots/ops.rs"]
mod ops;

impl<M, A> SequentialSpec for Slots<M, A>
where
    M: Copy + Debug + PartialEq,
    A: Clone + Debug + PartialEq,
{
    type Op = SOp<M, A>;
    type Ret = SRet<M, A>;

    fn invoke(&mut self, op: &SOp<M, A>) -> SRet<M, A> {
        self.run(op)
    }
}
