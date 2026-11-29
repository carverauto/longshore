// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The slots' sequential spec judges: a history the mailbox could give is
//! accepted, and one it could not give is refused, so a `loom` test that
//! records one cannot pass by accepting anything.

#[cfg(test)]
#[path = "seq_slots.rs"]
#[expect(
    dead_code,
    reason = "the spec is shared with the loom tests; these use part of it"
)]
mod seq_slots;

use longshore_mailbox::Recv;
use seq_slots::{SOp, SRet, Slots};
use stateright::semantics::{ConsistencyTester, LinearizabilityTester};

type Op = SOp<u32, u32>;
type Ret = SRet<u32, u32>;

/// Calls `(thread, op, ret)`, each begun and ended before the next.
#[cfg(test)]
fn judge(calls: Vec<(usize, Op, Ret)>) -> bool {
    let mut t = LinearizabilityTester::new(Slots::<u32, u32>::new(1, 1, 1));
    for (thread, op, ret) in calls {
        let _: &mut LinearizabilityTester<usize, Slots<u32, u32>> =
            t.on_invoke(thread, op).unwrap();
        let _: &mut LinearizabilityTester<usize, Slots<u32, u32>> =
            t.on_return(thread, ret).unwrap();
    }
    t.is_consistent()
}

#[cfg(test)]
fn send(caller: usize) -> Op {
    SOp::CallSend {
        caller,
        b: 0,
        build: |s| s + 1,
        closed: 0,
    }
}

#[test]
fn a_call_answered_by_the_receiver_is_consistent() {
    assert!(judge(vec![
        (1, send(1), SRet::Unit),
        (0, SOp::RecvParked(0), SRet::Got(Recv::Message(1))),
        (0, SOp::Answer(0, 0, 7), SRet::Tag(None)),
        (101, SOp::CallWait(1), SRet::Answer(7)),
    ]));
}

#[test]
fn a_call_answered_with_a_value_never_given_is_not() {
    assert!(!judge(vec![
        (1, send(1), SRet::Unit),
        (0, SOp::RecvParked(0), SRet::Got(Recv::Message(1))),
        (0, SOp::Answer(0, 0, 7), SRet::Tag(None)),
        (101, SOp::CallWait(1), SRet::Answer(8)),
    ]));
}

#[test]
fn a_wait_that_returns_before_any_send_is_not() {
    assert!(!judge(vec![
        (101, SOp::CallWait(1), SRet::Answer(7)),
        (1, send(1), SRet::Unit),
    ]));
}

#[test]
fn one_slot_handed_out_twice_is_not() {
    let poll = || SOp::PollOne {
        b: 0,
        blocking: false,
        open: true,
    };
    assert!(!judge(vec![
        (1, poll(), SRet::Slot(Some(0))),
        (2, poll(), SRet::Slot(Some(0))),
    ]));
}

#[test]
fn a_tag_returned_for_a_slot_never_detached_is_not() {
    assert!(!judge(vec![
        (
            1,
            SOp::SendSlot {
                b: 0,
                slot: 0,
                tag: Some(5),
                msg: 1
            },
            SRet::Sent(Ok(()))
        ),
        (0, SOp::RecvParked(0), SRet::Got(Recv::Message(1))),
        (0, SOp::Answer(0, 0, 7), SRet::Tag(Some(5))),
    ]));
}
