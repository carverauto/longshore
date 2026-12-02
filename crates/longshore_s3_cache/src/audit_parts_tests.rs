// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The check at rest, shown each kind of disagreement about the pieces
//! of a body: books no call of the cache leaves behind, written here by
//! hand.

use super::tests::{cache, slot};
use super::{ANSWER_OPS, PARTS_IDLE, PART_HOLD, PART_OPS, PART_ORDER, WAIT_OPS};
use crate::answer::ReadStatus;
use crate::cache::Cache;
use crate::conn::{bit, Answer, At, Part, Read, State, Want, K_PART, K_SEND};
use crate::refusal::Refusal;
use longshore_common::io::extents::Extent;

/// A read of `count` pieces, `placed` of them given places and `sent` of
/// them sent.
fn read(count: u32, placed: u32, sent: u32) -> Read {
    Read {
        count,
        placed,
        sent,
        ..Read::NONE
    }
}

/// A cache whose connection 0 is in `state` with `read`, its window's
/// first pieces `parts`, and `flying` in flight.
fn with(state: State, flying: u32, r: Read, parts: &[At]) -> Option<&'static str> {
    let mut c = cache();
    put(&mut c, state, flying, r, parts);
    c.audit().err().map(|b| b.what())
}

fn put(c: &mut Cache, state: State, flying: u32, r: Read, parts: &[At]) {
    c.conns[0] = slot(state, flying, Want::Nothing);
    c.conns[0].read = r;
    c.conns[0].answer = Answer::Read(ReadStatus::Ok);
    for (j, at) in parts.iter().enumerate() {
        c.parts[j] = Part {
            at: *at,
            ..Part::EMPTY
        };
    }
}

/// A chunk held once, as a piece holds it.
fn held(c: &mut Cache) -> Extent {
    c.x.take().unwrap()
}

const PART0: u32 = bit(K_PART);

#[test]
fn a_read_that_waits_has_nothing_on_its_socket() {
    let due = [At::Due];
    assert_eq!(with(State::Wait, 0, read(1, 1, 0), &due), None);
    let send = bit(K_SEND);
    assert_eq!(with(State::Wait, send, read(1, 1, 0), &due), Some(WAIT_OPS));
    let mut c = cache();
    put(&mut c, State::Wait, 0, read(1, 1, 0), &due);
    c.conns[0].want = Want::Send;
    assert_eq!(c.audit().unwrap_err().what(), WAIT_OPS);
}

#[test]
fn a_piece_being_sent_has_its_send_in_flight() {
    let mut c = cache();
    let chunk = held(&mut c);
    for (at, flying, agrees) in [
        (At::Sending(chunk), PART0, true),
        (At::Sending(chunk), 0, false),
        (At::Short(chunk), PART0, true),
        (At::Taken(chunk), 0, false),
        (At::Ready(chunk), PART0, false),
        (At::Ready(chunk), 0, true),
    ] {
        let sent = u32::from(matches!(at, At::Taken(_)));
        put(&mut c, State::Body, flying, read(2, 1, sent), &[at]);
        let found = c.audit().err().map(|b| b.what());
        assert_eq!(found, (!agrees).then_some(PART_OPS), "{at:?} {flying}");
    }
}

#[test]
fn a_body_has_nothing_in_flight_but_its_pieces_sends() {
    let mut c = cache();
    let chunk = held(&mut c);
    let send = bit(K_SEND) | PART0;
    put(
        &mut c,
        State::Body,
        send,
        read(1, 1, 0),
        &[At::Sending(chunk)],
    );
    assert_eq!(c.audit().unwrap_err().what(), ANSWER_OPS);
}

#[test]
fn a_piece_holds_a_chunk_that_is_held() {
    let mut c = cache();
    let chunk = held(&mut c);
    put(&mut c, State::Wait, 0, read(1, 1, 0), &[At::Ready(chunk)]);
    assert_eq!(c.audit(), Ok(()));
    let _: bool = c.x.release(chunk).unwrap();
    assert_eq!(c.audit().unwrap_err().what(), PART_HOLD, "let go of");
    // Two pieces of one chunk need two holds.
    let mut two = cache();
    let shared = held(&mut two);
    let pieces = [At::Ready(shared), At::Ready(shared)];
    put(&mut two, State::Wait, 0, read(2, 2, 0), &pieces);
    assert_eq!(two.audit().unwrap_err().what(), PART_HOLD);
    two.x.hold(shared).unwrap();
    assert_eq!(two.audit(), Ok(()));
}

#[test]
fn only_a_read_has_pieces() {
    let due = [At::Due];
    for state in [State::Head { have: 0 }, State::Answer { off: 0, len: 9 }] {
        let flying = if matches!(state, State::Head { .. }) {
            bit(crate::conn::K_RECV)
        } else {
            bit(K_SEND)
        };
        let mut c = cache();
        put(&mut c, state, flying, read(1, 1, 0), &due);
        c.conns[0].answer = Answer::Refused(Refusal::Busy);
        assert_eq!(c.audit().unwrap_err().what(), PARTS_IDLE, "{state:?}");
    }
    // A closing connection keeps only pieces whose sends are in flight.
    let mut c = cache();
    let chunk = held(&mut c);
    put(
        &mut c,
        State::Closing,
        PART0,
        read(1, 1, 0),
        &[At::Taken(chunk)],
    );
    assert_eq!(c.audit(), Ok(()));
    put(
        &mut c,
        State::Closing,
        PART0,
        read(1, 1, 0),
        &[At::Ready(chunk)],
    );
    assert_eq!(c.audit().unwrap_err().what(), PART_OPS);
    put(
        &mut c,
        State::Closing,
        bit(crate::conn::K_CLOSE),
        read(1, 1, 0),
        &[At::Ready(chunk)],
    );
    assert_eq!(c.audit().unwrap_err().what(), PARTS_IDLE);
}

#[test]
fn the_pieces_of_a_body_are_where_their_order_puts_them() {
    let mut c = cache();
    let chunk = held(&mut c);
    // Placed but not there; there but not placed; taken but not sent.
    for (r, at) in [
        (read(2, 1, 0), At::Empty),
        (read(2, 0, 0), At::Due),
        (read(2, 1, 0), At::Taken(chunk)),
        (read(2, 1, 1), At::Ready(chunk)),
        (read(1, 2, 0), At::Due),
        (read(2, 1, 2), At::Due),
    ] {
        let flying = if at.flying() { PART0 } else { 0 };
        put(&mut c, State::Body, flying, r, &[at]);
        assert_eq!(c.audit().unwrap_err().what(), PART_ORDER, "{r:?} {at:?}");
    }
    // Only the next piece to go is sent, and only in a body.
    let both = [At::Due, At::Sending(chunk)];
    put(&mut c, State::Body, bit(K_PART + 1), read(2, 2, 0), &both);
    assert_eq!(c.audit().unwrap_err().what(), PART_ORDER);
    put(
        &mut c,
        State::Wait,
        PART0,
        read(1, 1, 0),
        &[At::Sending(chunk)],
    );
    assert!(c.audit().is_err());
    // The last piece sent waits for its send's end beside the next.
    let behind = [At::Taken(chunk), At::Due];
    put(&mut c, State::Body, PART0, read(3, 2, 1), &behind);
    assert_eq!(c.audit(), Ok(()));
}
