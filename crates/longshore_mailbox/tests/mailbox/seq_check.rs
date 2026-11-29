// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The queue's sequential spec judges: histories the queue could give are
//! accepted, and histories it could not give are refused, so a `loom` test
//! that records one cannot pass by accepting anything.

#[cfg(test)]
#[path = "seq.rs"]
#[expect(
    dead_code,
    reason = "the spec is shared with the loom tests; these use part of it"
)]
mod seq;

use longshore_mailbox::Recv;
use seq::{QOp, QRet, Queue};
use stateright::semantics::{ConsistencyTester, LinearizabilityTester};

#[cfg(test)]
fn judge(calls: &[(usize, QOp, QRet)]) -> bool {
    let mut t = LinearizabilityTester::new(Queue::new(2));
    for (thread, op, ret) in calls {
        let _: &mut LinearizabilityTester<usize, Queue> = t.on_invoke(*thread, *op).unwrap();
        let _: &mut LinearizabilityTester<usize, Queue> =
            t.on_return(*thread, ret.clone()).unwrap();
    }
    t.is_consistent()
}

#[test]
fn a_message_sent_and_received_is_consistent() {
    assert!(judge(&[
        (1, QOp::TrySend(7), QRet::Sent(Ok(()))),
        (0, QOp::TryRecv, QRet::Got(Some(Recv::Message(7)))),
    ]));
}

#[test]
fn a_message_received_that_was_never_sent_is_not() {
    assert!(!judge(&[
        (1, QOp::TrySend(7), QRet::Sent(Ok(()))),
        (0, QOp::TryRecv, QRet::Got(Some(Recv::Message(8)))),
    ]));
}

#[test]
fn a_send_accepted_after_a_stop_completed_is_not() {
    assert!(!judge(&[
        (1, QOp::Stop, QRet::Unit),
        (2, QOp::TrySend(7), QRet::Sent(Ok(()))),
    ]));
}

#[test]
fn a_stop_delivered_twice_is_not() {
    assert!(!judge(&[
        (1, QOp::Stop, QRet::Unit),
        (0, QOp::TryRecv, QRet::Got(Some(Recv::Stop))),
        (0, QOp::TryRecv, QRet::Got(Some(Recv::Stop))),
    ]));
}

#[test]
fn a_poll_that_finds_nothing_is_consistent_at_any_time() {
    assert!(judge(&[
        (1, QOp::TrySend(7), QRet::Sent(Ok(()))),
        (0, QOp::TryRecv, QRet::Got(None)),
        (0, QOp::TryRecv, QRet::Got(Some(Recv::Message(7)))),
    ]));
}

#[test]
fn a_blocking_receive_never_returns_nothing() {
    assert!(!judge(&[(0, QOp::RecvParked, QRet::Got(None))]));
}
