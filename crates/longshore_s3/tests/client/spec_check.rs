// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The client's sequential spec judges: a history the client could give is
//! accepted, and one it could not give is refused, so a `loom` test that
//! records one cannot pass by accepting anything.

#[cfg(test)]
#[path = "model/spec.rs"]
mod spec;

use longshore_s3::client::Error;
use spec::{COp, CRet, Lanes};
use stateright::semantics::{ConsistencyTester, LinearizabilityTester};

/// Calls `(thread, op, ret)`, each begun and ended before the next, on one
/// lane with one buffer.
#[cfg(test)]
fn judge(calls: &[(usize, COp, CRet)]) -> bool {
    let mut t = LinearizabilityTester::new(Lanes::new(1, 1));
    for (thread, op, ret) in calls {
        let _: &mut LinearizabilityTester<usize, Lanes> = t.on_invoke(*thread, *op).unwrap();
        let _: &mut LinearizabilityTester<usize, Lanes> =
            t.on_return(*thread, ret.clone()).unwrap();
    }
    t.is_consistent()
}

const FAIL: COp = COp::Fail {
    lane: 0,
    quiet: true,
};

#[test]
fn an_erase_before_the_lane_fails_and_one_closed_after_are_consistent() {
    assert!(judge(&[
        (1, COp::Erase, CRet::Done(Ok(()))),
        (50, FAIL, CRet::Unit),
        (2, COp::Erase, CRet::Done(Err(Error::Closed))),
    ]));
}

#[test]
fn an_erase_that_ends_well_after_the_only_lane_failed_is_not() {
    assert!(!judge(&[
        (50, FAIL, CRet::Unit),
        (1, COp::Erase, CRet::Done(Ok(()))),
    ]));
}

#[test]
fn an_erase_closed_while_no_lane_failed_is_not() {
    assert!(!judge(&[(1, COp::Erase, CRet::Done(Err(Error::Closed)))]));
}

#[test]
fn two_callers_holding_the_one_buffer_at_once_is_not() {
    assert!(!judge(&[
        (1, COp::Buffer, CRet::Buffer(true)),
        (2, COp::Buffer, CRet::Buffer(true)),
    ]));
}

#[test]
fn a_buffer_given_back_and_lent_again_is_consistent() {
    assert!(judge(&[
        (1, COp::Buffer, CRet::Buffer(true)),
        (1, COp::DropBuffer(true), CRet::Unit),
        (2, COp::Buffer, CRet::Buffer(true)),
    ]));
}

#[test]
fn a_void_buffer_before_any_lane_failed_is_not() {
    assert!(!judge(&[(1, COp::Buffer, CRet::Buffer(false))]));
}

#[test]
fn a_store_with_a_void_buffer_that_ends_well_is_not() {
    assert!(!judge(&[
        (50, FAIL, CRet::Unit),
        (1, COp::Store(false), CRet::Done(Ok(()))),
    ]));
}

#[test]
fn a_poll_still_pending_is_consistent_whatever_the_lanes() {
    assert!(judge(&[(1, COp::ErasePoll, CRet::Pending)]));
    assert!(judge(&[
        (50, FAIL, CRet::Unit),
        (1, COp::ErasePoll, CRet::Pending),
    ]));
}
