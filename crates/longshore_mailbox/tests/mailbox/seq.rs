// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The queue as a sequential spec, for judging `loom` histories: what each
//! call returns when calls run one at a time. A call that would block
//! (`recv_parked` with nothing waiting, `wait_stop` before a stop) answers
//! `WouldBlock`, which no observed result equals, so the tester places it
//! later. A `try_recv` that finds nothing is valid at any time (see
//! `is_valid_step`): the queue's one departure from running calls one at a
//! time.

use longshore_mailbox::{Recv, TryRecv, TrySendError};
use stateright::semantics::SequentialSpec;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Entry {
    Msg(u32),
    Stop,
}

/// A queue built with `queue_parked`, one call at a time.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Queue {
    items: VecDeque<Entry>,
    count: usize,
    cap: usize,
    stopped: bool,
    queue_closed: bool,
    stop_requested: bool,
    stop_pending: bool,
    stop_seen: bool,
    receiver_closed: bool,
    senders: usize,
}

/// One call on the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QOp {
    TrySend(u32),
    Stop,
    Wake,
    CloneSender,
    DropSender,
    TryRecv,
    RecvParked,
    Close,
    WaitStop,
}

/// What a call on the queue returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QRet {
    Unit,
    /// `Ok`, or the refusal: `Full` or `Closed`.
    Sent(Result<(), bool>),
    /// What a receive got: `None` is `Empty`.
    Got(Option<Recv<u32>>),
    Items(Vec<Recv<u32>>),
    WouldBlock,
}

impl QRet {
    pub fn sent(r: Result<(), TrySendError<u32>>) -> QRet {
        QRet::Sent(r.map_err(|e| matches!(e, TrySendError::Full(_))))
    }

    pub fn recv(r: Recv<u32>) -> QRet {
        QRet::Got(Some(r))
    }

    pub fn try_recv(r: TryRecv<u32>) -> QRet {
        QRet::Got(match r {
            TryRecv::Message(m) => Some(Recv::Message(m)),
            TryRecv::Stop => Some(Recv::Stop),
            TryRecv::Closed => Some(Recv::Closed),
            TryRecv::Empty => None,
        })
    }
}

impl Queue {
    /// A queue of `cap` with one sender.
    pub fn new(cap: usize) -> Queue {
        Queue {
            items: VecDeque::new(),
            count: 0,
            cap,
            stopped: false,
            queue_closed: false,
            stop_requested: false,
            stop_pending: false,
            stop_seen: false,
            receiver_closed: false,
            senders: 1,
        }
    }

    fn try_recv(&mut self) -> Option<Recv<u32>> {
        if self.receiver_closed || self.stop_seen {
            return Some(Recv::Closed);
        }
        while let Some(e) = self.items.pop_front() {
            match e {
                Entry::Msg(m) => {
                    self.count -= 1;
                    return Some(Recv::Message(m));
                }
                Entry::Stop => self.stop_pending = true,
            }
        }
        if (self.stop_pending || self.senders == 0) && self.count == 0 {
            if self.stop_pending {
                self.stop_pending = false;
                self.stop_seen = true;
                return Some(Recv::Stop);
            }
            if !self.stopped {
                return Some(Recv::Closed);
            }
        }
        None
    }

    fn close(&mut self) -> Vec<Recv<u32>> {
        let mut out = Vec::new();
        if self.receiver_closed {
            return out;
        }
        self.queue_closed = true;
        while let Some(e) = self.items.pop_front() {
            match e {
                Entry::Msg(m) => {
                    self.count -= 1;
                    out.push(Recv::Message(m));
                }
                Entry::Stop => self.stop_pending = true,
            }
        }
        if self.stop_pending {
            self.stop_pending = false;
            self.stop_seen = true;
            out.push(Recv::Stop);
        }
        self.receiver_closed = true;
        out
    }
}

impl SequentialSpec for Queue {
    type Op = QOp;
    type Ret = QRet;

    /// As `invoke`, except that `try_recv` may find nothing at any time,
    /// with no effect. A send is accepted when it takes its place and
    /// written there after, and a dropped sender is seen by the receiver
    /// when its count is; until then a `try_recv` that polls can find
    /// nothing ready. `recv_parked` waits through both, so a message never
    /// delivered still fails the tests that block or loop for it.
    fn is_valid_step(&mut self, op: &QOp, ret: &QRet) -> bool {
        if *op == QOp::TryRecv && *ret == QRet::Got(None) {
            return true;
        }
        self.invoke(op) == *ret
    }

    fn invoke(&mut self, op: &QOp) -> QRet {
        match *op {
            QOp::TrySend(m) => QRet::Sent(if self.queue_closed || self.stopped {
                Err(false)
            } else if self.count >= self.cap {
                Err(true)
            } else {
                self.items.push_back(Entry::Msg(m));
                self.count += 1;
                Ok(())
            }),
            QOp::Stop => {
                self.stop_requested = true;
                if !(self.queue_closed || self.stopped) {
                    self.stopped = true;
                    self.items.push_back(Entry::Stop);
                }
                QRet::Unit
            }
            QOp::Wake => QRet::Unit,
            QOp::CloneSender => {
                self.senders += 1;
                QRet::Unit
            }
            QOp::DropSender => {
                self.senders -= 1;
                QRet::Unit
            }
            QOp::TryRecv => QRet::Got(self.try_recv()),
            QOp::RecvParked => match self.try_recv() {
                Some(r) => QRet::Got(Some(r)),
                None => QRet::WouldBlock,
            },
            QOp::Close => QRet::Items(self.close()),
            QOp::WaitStop => {
                if self.stop_seen || self.stop_pending || self.stop_requested || self.senders == 0 {
                    QRet::Unit
                } else {
                    QRet::WouldBlock
                }
            }
        }
    }
}
