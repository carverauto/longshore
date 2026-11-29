// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The shareable client as a sequential spec, for judging `loom` histories.
//!
//! A caller sees little of the client: an erase or store ends `Ok` or
//! `Closed`, and a buffer comes back real or void. Which lane serves a
//! call is the client's own choice. So the spec says what those results
//! can mean: `Ok` while some lane is open, `Closed` once some lane has
//! failed, no more real buffers held at once than the lanes lend, and a
//! void buffer only from a failed lane. A lane's failure is recorded by its
//! own I/O thread, around `Worker::abandon`.

use longshore_s3::client::Error;
use stateright::semantics::SequentialSpec;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Lane {
    failed: bool,
    void: bool,
    free: u32,
}

/// The client's lanes, one call at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lanes {
    lanes: Vec<Lane>,
}

/// One call on the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum COp {
    /// Lane `n` fails; `quiet` when its kernel is known to have stopped.
    Fail {
        lane: usize,
        quiet: bool,
    },
    Erase,
    /// One poll of an erase.
    ErasePoll,
    Buffer,
    /// A store with a buffer that is real (`true`) or void.
    Store(bool),
    /// A buffer dropped: real (`true`) or void.
    DropBuffer(bool),
}

/// What a call returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CRet {
    Unit,
    Pending,
    Done(Result<(), Error>),
    /// A buffer: real (`true`) or void.
    Buffer(bool),
    WouldBlock,
}

impl Lanes {
    /// `lanes` lanes, each lending `buffers` buffers.
    pub fn new(lanes: usize, buffers: u32) -> Lanes {
        let lane = Lane {
            failed: false,
            void: false,
            free: buffers,
        };
        Lanes {
            lanes: vec![lane; lanes],
        }
    }

    fn open(&self) -> bool {
        self.lanes.iter().any(|l| !l.failed)
    }

    fn some_failed(&self) -> bool {
        self.lanes.iter().any(|l| l.failed)
    }

    /// An operation's result, if it can be the one observed.
    fn ended(&self, observed: &Result<(), Error>) -> bool {
        match observed {
            Ok(()) => self.open(),
            Err(Error::Closed) => self.some_failed(),
            Err(_) => false,
        }
    }
}

impl SequentialSpec for Lanes {
    type Op = COp;
    type Ret = CRet;

    fn invoke(&mut self, op: &COp) -> CRet {
        match *op {
            COp::Fail { lane, quiet } => {
                self.lanes[lane].failed = true;
                self.lanes[lane].void |= !quiet;
                CRet::Unit
            }
            COp::Buffer => {
                let failed = self.some_failed();
                match self.lanes.iter_mut().find(|l| !l.failed && l.free > 0) {
                    Some(l) => {
                        l.free -= 1;
                        CRet::Buffer(true)
                    }
                    None if failed => CRet::Buffer(false),
                    None => CRet::WouldBlock,
                }
            }
            COp::DropBuffer(real) => {
                if real {
                    if let Some(l) = self.lanes.iter_mut().find(|l| !l.void) {
                        l.free += 1;
                    }
                }
                CRet::Unit
            }
            COp::Erase | COp::ErasePoll | COp::Store(_) => CRet::WouldBlock,
        }
    }

    /// Results that the client chooses among: an erase or store may end
    /// `Ok` while a lane is open and `Closed` once one has failed; a void
    /// buffer's store always ends `Closed`; a poll may still be pending.
    fn is_valid_step(&mut self, op: &COp, ret: &CRet) -> bool {
        match (op, ret) {
            (COp::Erase, CRet::Done(r)) | (COp::ErasePoll, CRet::Done(r)) => self.ended(r),
            (COp::ErasePoll, CRet::Pending) => true,
            (COp::Store(true), CRet::Done(r)) => self.ended(r),
            (COp::Store(false), CRet::Done(r)) => *r == Err(Error::Closed),
            (COp::Buffer, CRet::Buffer(false)) => self.some_failed(),
            _ => self.invoke(op) == *ret,
        }
    }
}
