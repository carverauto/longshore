// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Each call the slot tests make, recorded in their history: `t` is the
//! thread, `b` the mailbox.

use crate::history::History;
use crate::seq_slots::{SOp, SRet, Slots};
use core::fmt::Debug;
use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use longshore_mailbox::{block_on, Receiver, Recv, Sender, SlotWaiter, TrySendError};
use std::sync::Arc;

pub type H<M, A> = Arc<History<Slots<M, A>>>;

/// Where a call's wait is recorded: its own thread id, shifted.
const SHADOW: usize = 100;

/// How a call is waited for.
#[derive(Clone, Copy)]
pub enum Wait {
    /// `CallFuture::wait`.
    Blocking,
    /// `block_on` of the future.
    Future,
    /// One poll, then `block_on` if it was pending.
    PollThenBlock,
}

/// What a `SlotWaiter` is told about the mailbox being open.
#[derive(Clone, Copy)]
pub enum Open {
    /// `|| !tx.is_closed()`.
    Mailbox,
    /// `|| true`.
    Always,
}

pub trait Msg: Copy + Debug + PartialEq + Send + 'static {}
impl<T: Copy + Debug + PartialEq + Send + 'static> Msg for T {}
pub trait Ans: Clone + Debug + PartialEq + Send + 'static {}
impl<T: Clone + Debug + PartialEq + Send + 'static> Ans for T {}

pub fn clone_sender<M: Msg, A: Ans>(
    h: &H<M, A>,
    t: usize,
    b: usize,
    tx: &Sender<M, A>,
) -> Sender<M, A> {
    h.record(t, SOp::CloneSender(b), || (tx.clone(), SRet::Unit))
}

pub fn drop_sender<M: Msg, A: Ans>(h: &H<M, A>, t: usize, b: usize, tx: Sender<M, A>) {
    h.record(t, SOp::DropSender(b), || (drop(tx), SRet::Unit));
}

pub fn stop<M: Msg, A: Ans>(h: &H<M, A>, t: usize, b: usize, tx: &Sender<M, A>) {
    h.record(t, SOp::Stop(b), || (tx.stop(), SRet::Unit));
}

pub fn recv<M: Msg, A: Ans>(h: &H<M, A>, t: usize, b: usize, rx: &mut Receiver<M, A>) -> Recv<M> {
    h.record(t, SOp::RecvParked(b), || {
        let r = rx.recv_parked();
        (r, SRet::Got(r))
    })
}

pub fn answer<M: Msg, A: Ans>(
    h: &H<M, A>,
    t: usize,
    b: usize,
    rx: &mut Receiver<M, A>,
    slot: u32,
    value: A,
) -> Option<u32> {
    h.record(t, SOp::Answer(b, slot, value.clone()), || {
        let tag = rx.answer(slot, value);
        (tag, SRet::Tag(tag))
    })
}

/// One poll for a slot, which must not be pending.
pub fn poll_one<M: Msg, A: Ans>(
    h: &H<M, A>,
    t: usize,
    b: usize,
    w: &mut SlotWaiter,
    tx: &Sender<M, A>,
    open: Open,
) -> Option<u32> {
    let mut cx = Context::from_waker(Waker::noop());
    let op = SOp::PollOne {
        b,
        blocking: false,
        open: matches!(open, Open::Mailbox),
    };
    let got = h.record(t, op, || {
        let got = match open {
            Open::Mailbox => w.poll_one(tx.pool(), || !tx.is_closed(), &mut cx),
            Open::Always => w.poll_one(tx.pool(), || true, &mut cx),
        };
        let ret = match got {
            Poll::Pending => SRet::Pending,
            Poll::Ready(slot) => SRet::Slot(slot),
        };
        (got, ret)
    });
    let Poll::Ready(slot) = got else {
        panic!("a slot was expected at once");
    };
    slot
}

/// A poll for a slot driven until it is ready.
pub fn poll_one_blocking<M: Msg, A: Ans>(
    h: &H<M, A>,
    t: usize,
    b: usize,
    w: &mut SlotWaiter,
    tx: &Sender<M, A>,
) -> Option<u32> {
    let op = SOp::PollOne {
        b,
        blocking: true,
        open: true,
    };
    h.record(t, op, || {
        let slot = block_on(core::future::poll_fn(|cx| {
            w.poll_one(tx.pool(), || !tx.is_closed(), cx)
        }));
        (slot, SRet::Slot(slot))
    })
}

pub fn poll_take<M: Msg, A: Ans>(
    h: &H<M, A>,
    t: usize,
    b: usize,
    rx: &Receiver<M, A>,
) -> Option<u32> {
    let mut cx = Context::from_waker(Waker::noop());
    h.record(t, SOp::PollTake(b), || {
        match rx.pool().poll_take(999, &mut cx) {
            Poll::Ready(slot) => (Some(slot), SRet::Taken(slot)),
            Poll::Pending => (None, SRet::Pending),
        }
    })
}

/// A slot from either of mailboxes 0 and 1, driven until ready.
pub fn poll_many<M: Msg, A: Ans>(
    h: &H<M, A>,
    t: usize,
    tx0: &Sender<M, A>,
    tx1: &Sender<M, A>,
) -> Option<(usize, u32)> {
    let op = SOp::PollMany {
        boxes: vec![0, 1],
        first: 0,
        take_closed: false,
    };
    h.record(t, op, || {
        let mut w = SlotWaiter::new();
        let got = block_on(core::future::poll_fn(|cx| {
            w.poll_many(&[tx0, tx1], 0, |s| s.pool(), |s| !s.is_closed(), false, cx)
        }));
        (got, SRet::Many(got))
    })
}

pub fn give<M: Msg, A: Ans>(h: &H<M, A>, t: usize, b: usize, tx: &Sender<M, A>, slot: u32) {
    h.record(t, SOp::Give(b, slot), || (tx.pool().give(slot), SRet::Unit));
}

pub fn send_slot<M: Msg, A: Ans>(
    h: &H<M, A>,
    t: usize,
    b: usize,
    tx: &Sender<M, A>,
    slot: u32,
    tag: Option<u32>,
    msg: M,
) -> Result<(), TrySendError<M>> {
    h.record(t, SOp::SendSlot { b, slot, tag, msg }, || {
        let r = tx.send_slot(slot, tag, msg);
        let ret = SRet::Sent(r.map_err(|e| matches!(e, TrySendError::Full(_))));
        (r, ret)
    })
}

pub fn detach<M: Msg, A: Ans>(
    h: &H<M, A>,
    t: usize,
    b: usize,
    tx: &Sender<M, A>,
    slot: u32,
) -> Option<A> {
    h.record(t, SOp::Detach(b, slot), || {
        let got = tx.detach(slot);
        (got.clone(), SRet::Detached(got))
    })
}

pub fn poll_answer<M: Msg, A: Ans>(
    h: &H<M, A>,
    t: usize,
    b: usize,
    tx: &Sender<M, A>,
    slot: u32,
    blocking: bool,
) -> Option<A> {
    let mut cx = Context::from_waker(Waker::noop());
    h.record(t, SOp::PollAnswer { b, slot, blocking }, || {
        let got = if blocking {
            Some(block_on(core::future::poll_fn(|c| tx.poll_answer(slot, c))))
        } else {
            match tx.poll_answer(slot, &mut cx) {
                Poll::Ready(a) => Some(a),
                Poll::Pending => None,
            }
        };
        let ret = got.clone().map_or(SRet::Pending, SRet::Answer);
        (got, ret)
    })
}

pub fn close<M: Msg, A: Ans>(
    h: &H<M, A>,
    t: usize,
    b: usize,
    rx: &mut Receiver<M, A>,
    closed: &A,
) -> (Vec<Recv<M>>, Vec<u32>) {
    h.record(t, SOp::Close(b, closed.clone()), || {
        let (mut items, mut tags) = (Vec::new(), Vec::new());
        rx.close(
            |item| items.push(item),
            || closed.clone(),
            |tag| tags.push(tag),
        );
        ((items.clone(), tags.clone()), SRet::Closed(items, tags))
    })
}

/// A `call`, recorded as its send and its wait, both spanning it.
pub fn call<M: Msg, A: Ans>(
    h: &H<M, A>,
    t: usize,
    b: usize,
    tx: &Sender<M, A>,
    build: fn(u32) -> M,
    closed: A,
    how: Wait,
) -> A {
    h.invoke(
        t,
        SOp::CallSend {
            caller: t,
            b,
            build,
            closed: closed.clone(),
        },
    );
    h.invoke(SHADOW + t, SOp::CallWait(t));
    let answer = match how {
        Wait::Blocking => tx.call(build, closed).wait(),
        Wait::Future => block_on(tx.call(build, closed)),
        Wait::PollThenBlock => {
            let mut f = pin!(tx.call(build, closed));
            let mut cx = Context::from_waker(Waker::noop());
            match f.as_mut().poll(&mut cx) {
                Poll::Ready(a) => a,
                Poll::Pending => block_on(f),
            }
        }
    };
    h.returned(t, SRet::Unit);
    h.returned(SHADOW + t, SRet::Answer(answer.clone()));
    answer
}

/// A `call` polled once and dropped, answered or not.
pub fn poll_once_then_drop<M: Msg, A: Ans>(
    h: &H<M, A>,
    t: usize,
    b: usize,
    tx: &Sender<M, A>,
    build: fn(u32) -> M,
    closed: A,
) {
    h.invoke(
        t,
        SOp::CallSend {
            caller: t,
            b,
            build,
            closed: closed.clone(),
        },
    );
    h.invoke(SHADOW + t, SOp::CallCheck(t));
    let mut fut = Box::pin(tx.call(build, closed));
    let mut cx = Context::from_waker(Waker::noop());
    let polled = fut.as_mut().poll(&mut cx);
    h.returned(t, SRet::Unit);
    h.returned(
        SHADOW + t,
        match polled {
            Poll::Ready(a) => SRet::Answer(a),
            Poll::Pending => SRet::Pending,
        },
    );
    h.record(t, SOp::CallDrop(t), || (drop(fut), SRet::Unit));
}
