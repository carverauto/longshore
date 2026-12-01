// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The check at rest, shown each kind of disagreement: books no call of
//! the cache leaves behind, so they are written here by hand.

use super::{
    ACCEPT, ANSWER_DONE, ANSWER_OPS, CLOSING_OPS, HEAD_FULL, HEAD_OPS, IDLE_SLOT, LISTENER, STOPPED,
};
use crate::cache::{Cache, Told};
use crate::conn::{bit, Conn, State, Want, K_CLOSE, K_RECV, K_SEND};
use crate::listen::Listening;
use crate::store::{StoreSizes, BLOCK_MIN};
use crate::{CacheConfig, CacheSizes};
use longshore_common::io::Limits;

const HEAD: u32 = 1024;

/// A cache of three connections, a store of four chunks and no origin.
pub(super) fn cache() -> Cache {
    let base = Limits::BASE.with_small_buffer_size(HEAD);
    let store = StoreSizes::new(4, 4).with_block(BLOCK_MIN);
    let (limits, config) = CacheConfig::plan(base, CacheSizes::new(3, store)).unwrap();
    Cache::new(config, &limits, Vec::new()).unwrap()
}

/// What the check says of a cache whose slot 0 is `slot`.
fn with(slot: Conn) -> Option<&'static str> {
    let mut c = cache();
    c.conns[0] = slot;
    c.audit().err().map(|b| b.what())
}

pub(super) fn slot(state: State, flying: u32, want: Want) -> Conn {
    Conn {
        state,
        flying,
        want,
        ..Conn::FREE
    }
}

const RECV: u32 = bit(K_RECV);
const SEND: u32 = bit(K_SEND);
const CLOSE: u32 = bit(K_CLOSE);

#[test]
fn a_cache_as_built_agrees() {
    assert_eq!(cache().audit(), Ok(()));
}

#[test]
fn the_accept_in_flight_has_exactly_one_slot() {
    let kept = slot(State::Accepting, 0, Want::Nothing);
    let mut c = cache();
    c.listeners[0].accepting = true;
    assert_eq!(c.audit().unwrap_err().what(), ACCEPT, "no slot kept");
    c.conns[1] = kept;
    assert_eq!(c.audit(), Ok(()));
    c.conns[2] = kept;
    assert_eq!(c.audit().unwrap_err().what(), ACCEPT, "two slots kept");
    c.listeners[0].accepting = false;
    c.conns[2] = Conn::FREE;
    assert_eq!(
        c.audit().unwrap_err().what(),
        ACCEPT,
        "a slot kept for no accept"
    );
}

#[test]
fn a_slot_with_no_connection_has_nothing() {
    assert_eq!(
        with(slot(State::Free, RECV, Want::Nothing)),
        Some(IDLE_SLOT)
    );
    assert_eq!(with(slot(State::Free, 0, Want::Close)), Some(IDLE_SLOT));
    let ahead = Conn {
        ahead: 1,
        ..Conn::FREE
    };
    assert_eq!(with(ahead), Some(IDLE_SLOT));
    // A slot kept for the accept is as empty.
    let mut c = cache();
    c.listeners[0].accepting = true;
    c.conns[0] = slot(State::Accepting, CLOSE, Want::Nothing);
    assert_eq!(c.audit().unwrap_err().what(), IDLE_SLOT);
}

#[test]
fn a_head_being_read_has_its_receive_and_nothing_else() {
    let head = State::Head { have: 5 };
    assert_eq!(with(slot(head, RECV, Want::Nothing)), None);
    assert_eq!(with(slot(head, 0, Want::Recv)), None, "waiting for room");
    for (flying, want) in [
        (0, Want::Nothing),
        (RECV, Want::Recv),
        (RECV | SEND, Want::Nothing),
        (RECV | CLOSE, Want::Nothing),
        (SEND, Want::Nothing),
        (0, Want::Send),
        (0, Want::Close),
        (RECV, Want::Close),
    ] {
        assert_eq!(
            with(slot(head, flying, want)),
            Some(HEAD_OPS),
            "{flying} {want:?}"
        );
    }
}

#[test]
fn a_head_is_shorter_than_its_buffer_while_it_is_read() {
    let last = State::Head { have: HEAD - 1 };
    assert_eq!(with(slot(last, RECV, Want::Nothing)), None);
    for have in [HEAD, HEAD + 1] {
        let full = State::Head { have };
        assert_eq!(with(slot(full, RECV, Want::Nothing)), Some(HEAD_FULL));
    }
}

#[test]
fn an_answer_being_sent_has_its_send_and_nothing_else() {
    let answer = State::Answer { off: 0, len: 9 };
    assert_eq!(with(slot(answer, SEND, Want::Nothing)), None);
    assert_eq!(with(slot(answer, 0, Want::Send)), None, "waiting for room");
    for (flying, want) in [
        (0, Want::Nothing),
        (SEND, Want::Send),
        (SEND | RECV, Want::Nothing),
        (RECV, Want::Nothing),
        (0, Want::Recv),
        (SEND, Want::Close),
    ] {
        assert_eq!(
            with(slot(answer, flying, want)),
            Some(ANSWER_OPS),
            "{flying} {want:?}"
        );
    }
}

#[test]
fn an_answer_being_sent_has_bytes_left() {
    let nearly = State::Answer { off: 8, len: 9 };
    assert_eq!(with(slot(nearly, SEND, Want::Nothing)), None);
    for off in [9, 10] {
        let done = State::Answer { off, len: 9 };
        assert_eq!(with(slot(done, SEND, Want::Nothing)), Some(ANSWER_DONE));
    }
}

#[test]
fn a_closing_slot_waits_for_something() {
    // Its close, in flight or waiting for room, or what else it had in
    // flight when its close completed first.
    for (flying, want) in [
        (CLOSE, Want::Nothing),
        (0, Want::Close),
        (RECV, Want::Nothing),
        (CLOSE | SEND, Want::Nothing),
    ] {
        assert_eq!(
            with(slot(State::Closing, flying, want)),
            None,
            "{flying} {want:?}"
        );
    }
    for want in [Want::Nothing, Want::Recv, Want::Send] {
        assert_eq!(
            with(slot(State::Closing, 0, want)),
            Some(CLOSING_OPS),
            "{want:?}"
        );
    }
}

#[test]
fn a_closing_slot_may_wait_for_its_call_at_the_origin_alone() {
    // Its client gone while its call, or its read relayed, is at the
    // origin: closed, it is freed once the call ends.
    let mut closed = slot(State::Closing, 0, Want::Nothing);
    closed.write.relaying = true;
    assert_eq!(super::slot(&closed, None, 64), None);
    closed.write.relaying = false;
    assert_eq!(super::slot(&closed, None, 64), Some(CLOSING_OPS));
}

#[test]
fn a_listeners_close_waits_for_room_only_while_it_closes() {
    for (st, agrees) in [
        (Listening::Idle, false),
        (Listening::Open, false),
        (Listening::Closing, true),
        (Listening::Closed, false),
    ] {
        let mut c = cache();
        c.listeners[0].st = st;
        c.listeners[0].want_close = true;
        let found = c.audit().err().map(|b| b.what());
        assert_eq!(found, (!agrees).then_some(LISTENER), "{st:?}");
    }
}

#[test]
fn a_cache_that_reported_itself_stopped_holds_nothing() {
    for told in [Told::Queued, Told::Taken] {
        let mut c = cache();
        c.told = told;
        assert_eq!(c.audit(), Ok(()), "never listened, nothing held");
        c.listeners[0].st = Listening::Closed;
        assert_eq!(c.audit(), Ok(()));
        for st in [Listening::Open, Listening::Closing] {
            c.listeners[0].st = st;
            assert_eq!(c.audit().unwrap_err().what(), STOPPED, "{st:?}");
        }
        c.listeners[0].st = Listening::Closed;
        c.conns[2] = slot(State::Closing, CLOSE, Want::Nothing);
        assert_eq!(c.audit().unwrap_err().what(), STOPPED, "a slot is held");
    }
    // Before it reports, a stopping cache may hold anything.
    let mut c = cache();
    c.stopping = true;
    c.listeners[0].st = Listening::Closing;
    c.conns[2] = slot(State::Closing, CLOSE, Want::Nothing);
    assert_eq!(c.audit(), Ok(()));
}
