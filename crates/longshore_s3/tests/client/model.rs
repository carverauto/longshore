// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The hand-offs between callers and I/O threads, run in every order a
//! model checker can reach.
//!
//! Each test is a few threads: callers, and one thread per lane running the
//! real [`Worker`] over the simulator. `loom` runs the test again and again,
//! switching threads at every lock, atomic, condition variable and park in
//! `longshore_s3::client`, and fails if any order ends in a panic or leaves a
//! thread waiting for ever. A lost wake-up shows up as the second.
//!
//! This file is empty in an ordinary build. Run it with
//! `scripts/test-model.sh`.

#![cfg(longshore_model)]

#[cfg(test)]
#[path = "../store/common/mod.rs"]
mod common;
#[cfg(test)]
#[path = "../../../longshore_common/tests/explore/history.rs"]
mod history;
#[cfg(test)]
#[path = "model/machine.rs"]
mod machine;
#[cfg(test)]
#[path = "model/membership.rs"]
mod membership;
#[cfg(test)]
#[path = "model/spec.rs"]
mod spec;

use core::task::Poll;
use history::History;
use longshore_s3::client::{Budget, Buffer, Client, Error};
use longshore_s3::object_lock::{LegalHold, ObjectLock};
use longshore_s3::report::{End, Put, Report};
use machine::*;
use spec::{COp, CRet, Lanes};

fn erase(h: &H, t: usize, client: &Client, key: &str) -> Result<(), Error> {
    h.record(t, COp::Erase, || {
        let r = client.erase(key).wait();
        (r, CRet::Done(r))
    })
}

fn erase_future(h: &H, t: usize, client: &Client, key: &str) -> Result<(), Error> {
    h.record(t, COp::Erase, || {
        let r = block_on(client.erase(key));
        (r, CRet::Done(r))
    })
}

/// One poll of an erase, which the caller then leaves.
fn erase_polled<'c>(
    h: &H,
    t: usize,
    client: &'c Client,
    key: &str,
) -> std::pin::Pin<Box<impl core::future::Future<Output = Result<(), Error>> + 'c>> {
    let mut pending = Box::pin(client.erase(key));
    h.record(t, COp::ErasePoll, || match poll_once(pending.as_mut()) {
        Poll::Ready(r) => ((), CRet::Done(r)),
        Poll::Pending => ((), CRet::Pending),
    });
    pending
}

fn buffer(h: &H, t: usize, client: &Client) -> Buffer {
    h.record(t, COp::Buffer, || {
        let body = client.buffer_blocking();
        let real = !body.is_empty();
        (body, CRet::Buffer(real))
    })
}

fn buffer_future(h: &H, t: usize, client: &Client) -> Buffer {
    h.record(t, COp::Buffer, || {
        let body = block_on(client.buffer());
        let real = !body.is_empty();
        (body, CRet::Buffer(real))
    })
}

fn store(
    h: &H,
    t: usize,
    client: &Client,
    key: &str,
    body: Buffer,
    len: usize,
) -> (Result<(), Error>, Buffer) {
    let real = !body.is_empty();
    h.record(t, COp::Store(real), || {
        let (r, body) = client.store(key, body, len).wait();
        ((r, body), CRet::Done(r))
    })
}

fn store_future(
    h: &H,
    t: usize,
    client: &Client,
    key: &str,
    body: Buffer,
    len: usize,
) -> (Result<(), Error>, Buffer) {
    let real = !body.is_empty();
    h.record(t, COp::Store(real), || {
        let (r, body) = block_on(client.store(key, body, len));
        ((r, body), CRet::Done(r))
    })
}

fn report_to_unit(r: Result<Report, Error>) -> Result<(), Error> {
    match r {
        Ok(report) => match report.end() {
            End::Answered(_) => Ok(()),
            End::NotSent(_) | End::Unknown(_) => Err(Error::Closed),
        },
        Err(e) => Err(e),
    }
}

fn erase_version(h: &H, t: usize, client: &Client, key: &str) -> Result<(), Error> {
    h.record(t, COp::Erase, || {
        let r = report_to_unit(
            client
                .erase_version(key, None, true, Budget::UNLIMITED)
                .wait(),
        );
        (r, CRet::Done(r))
    })
}

fn put_locked(
    h: &H,
    t: usize,
    client: &Client,
    key: &str,
    body: Buffer,
    len: usize,
) -> (Result<(), Error>, Buffer) {
    let real = !body.is_empty();
    let options =
        Put::default().with_object_lock(ObjectLock::new().with_legal_hold(Some(LegalHold::On)));
    h.record(t, COp::Store(real), || {
        let (r, body) = client
            .put(key, body, len, &options, Budget::UNLIMITED)
            .wait();
        let r = report_to_unit(r);
        ((r, body), CRet::Done(r))
    })
}

fn give_back(h: &H, t: usize, body: Buffer) {
    let real = !body.is_empty();
    h.record(t, COp::DropBuffer(real), || (drop(body), CRet::Unit));
}

#[test]
fn two_blocking_callers_share_one_operation_slot() {
    model(|| {
        let h: H = History::new(Lanes::new(1, 1));
        let w = World::new(&[Fate::Serve], 1, 1, &h);
        let other = w.client().clone();
        let a = h.clone();
        let t = spawn(move || assert_eq!(erase(&a, 1, &other, "a"), Ok(())));
        assert_eq!(erase(&h, 0, w.client(), "b"), Ok(()));
        t.join().unwrap();
        w.end();
        h.assert_consistent();
    });
}

#[test]
fn a_future_and_a_blocking_caller_share_one_operation_slot() {
    model(|| {
        let h: H = History::new(Lanes::new(1, 1));
        let w = World::new(&[Fate::Serve], 1, 1, &h);
        let other = w.client().clone();
        let a = h.clone();
        let t = spawn(move || assert_eq!(erase_future(&a, 1, &other, "a"), Ok(())));
        assert_eq!(erase(&h, 0, w.client(), "b"), Ok(()));
        t.join().unwrap();
        w.end();
        h.assert_consistent();
    });
}

#[test]
fn two_callers_share_one_buffer() {
    model(|| {
        let h: H = History::new(Lanes::new(1, 1));
        let w = World::new(&[Fate::Serve], 2, 1, &h);
        let other = w.client().clone();
        let a = h.clone();
        let t = spawn(move || {
            let body = buffer_future(&a, 1, &other);
            let (stored, body) = store_future(&a, 1, &other, "a", body, 100);
            assert_eq!(stored, Ok(()));
            give_back(&a, 1, body);
        });
        let body = buffer(&h, 0, w.client());
        let (stored, body) = store(&h, 0, w.client(), "b", body, 100);
        assert_eq!(stored, Ok(()));
        give_back(&h, 0, body);
        t.join().unwrap();
        w.end();
        h.assert_consistent();
    });
}

#[test]
fn an_operation_dropped_unfinished_gives_its_slot_to_the_next_caller() {
    model(|| {
        let h: H = History::new(Lanes::new(1, 1));
        let w = World::new(&[Fate::Serve], 1, 1, &h);
        let other = w.client().clone();
        let a = h.clone();
        let t = spawn(move || assert_eq!(erase(&a, 1, &other, "b"), Ok(())));
        // Sent if the slot was free, queued for it if not, then let go:
        // pending or answered, the caller walks away from it.
        drop(erase_polled(&h, 0, w.client(), "a"));
        t.join().unwrap();
        assert_eq!(erase(&h, 0, w.client(), "c"), Ok(()));
        w.end();
        h.assert_consistent();
    });
}

#[test]
fn a_waiter_that_gives_up_passes_its_turn_on() {
    model_within(1, || {
        let h: H = History::new(Lanes::new(1, 1));
        let w = World::new(&[Fate::Serve], 1, 1, &h);
        let (second, third) = (w.client().clone(), w.client().clone());
        let (a, b) = (h.clone(), h.clone());
        let gives_up = spawn(move || {
            // Pending or answered: either way the caller walks away from it.
            drop(erase_polled(&a, 1, &second, "b"));
        });
        let waits = spawn(move || assert_eq!(erase(&b, 2, &third, "c"), Ok(())));
        assert_eq!(erase(&h, 0, w.client(), "a"), Ok(()));
        gives_up.join().unwrap();
        waits.join().unwrap();
        w.end();
        h.assert_consistent();
    });
}

/// Ok, or closed because the lane failed first.
fn ended(result: Result<(), Error>) {
    assert!(matches!(result, Ok(()) | Err(Error::Closed)), "{result:?}");
}

#[test]
fn callers_of_a_lane_that_fails_all_get_an_answer() {
    for after_turns in [0, 1] {
        model(move || {
            let fate = Fate::Fail {
                quiet: true,
                after_turns,
            };
            let h: H = History::new(Lanes::new(1, 1));
            let w = World::new(&[fate], 1, 1, &h);
            let other = w.client().clone();
            let a = h.clone();
            let t = spawn(move || ended(erase(&a, 1, &other, "a")));
            ended(erase_future(&h, 0, w.client(), "b"));
            t.join().unwrap();
            w.end();
            h.assert_consistent();
        });
    }
}

#[test]
fn callers_holding_buffers_of_a_lane_that_cannot_be_stopped_all_get_an_answer() {
    for after_turns in [0, 1] {
        model(move || {
            let fate = Fate::Fail {
                quiet: false,
                after_turns,
            };
            let h: H = History::new(Lanes::new(1, 1));
            let w = World::new(&[fate], 2, 1, &h);
            let other = w.client().clone();
            let store_one =
                |history: &H, t: usize, client: longshore_s3::client::Client, key: &str| {
                    let body = buffer(history, t, &client);
                    let void = body.is_empty();
                    let (stored, body) = store(history, t, &client, key, body, 0);
                    if void {
                        assert_eq!(stored, Err(Error::Closed));
                    } else {
                        ended(stored);
                    }
                    give_back(history, t, body);
                };
            let a = h.clone();
            let t = spawn(move || store_one(&a, 1, other, "a"));
            store_one(&h, 0, w.client().clone(), "b");
            t.join().unwrap();
            w.end();
            h.assert_consistent();
        });
    }
}

#[test]
fn a_caller_waiting_for_a_slot_when_its_lane_fails_stops_waiting() {
    for after_turns in [0, 1] {
        model(move || {
            let fate = Fate::Fail {
                quiet: true,
                after_turns,
            };
            let h: H = History::new(Lanes::new(1, 1));
            let w = World::new(&[fate], 1, 1, &h);
            // Takes the lane's one slot if the lane is still open, and is
            // then left alone: its caller does not come back for the result.
            let held = erase_polled(&h, 0, w.client(), "a");
            let other = w.client().clone();
            let a = h.clone();
            // The slot will not come back, so this ends only because the
            // lane closing wakes it.
            let t = spawn(move || assert_eq!(erase(&a, 1, &other, "b"), Err(Error::Closed)));
            t.join().unwrap();
            drop(held);
            w.end();
            h.assert_consistent();
        });
    }
}

#[test]
fn a_caller_waiting_for_a_buffer_when_the_last_lane_fails_stops_waiting() {
    for quiet in [true, false] {
        model(move || {
            let fate = Fate::Fail {
                quiet,
                after_turns: 0,
            };
            let h: H = History::new(Lanes::new(1, 1));
            let w = World::new(&[fate], 1, 1, &h);
            // The lane's one buffer, unless the lane has failed already.
            let held = buffer(&h, 0, w.client());
            let other = w.client().clone();
            let a = h.clone();
            // No buffer will come back, so this ends only because the lane
            // closing wakes it, and then with a void buffer.
            let t = spawn(move || {
                let waited_for = buffer(&a, 1, &other);
                if !waited_for.is_empty() {
                    let again = buffer(&a, 1, &other);
                    assert!(!again.is_empty());
                    give_back(&a, 1, again);
                }
                give_back(&a, 1, waited_for);
            });
            t.join().unwrap();
            give_back(&h, 0, held);
            w.end();
            h.assert_consistent();
        });
    }
}

#[test]
fn with_one_lane_failing_an_erase_ends_and_the_next_runs_on_the_other() {
    model_within(1, || {
        let failing = Fate::Fail {
            quiet: true,
            after_turns: 0,
        };
        let h: H = History::new(Lanes::new(2, 1));
        let w = World::new(&[failing, Fate::Serve], 1, 1, &h);
        let other = w.client().clone();
        let a = h.clone();
        let t = spawn(move || ended(erase(&a, 1, &other, "a")));
        ended(erase(&h, 0, w.client(), "b"));
        t.join().unwrap();
        w.failed(0);
        assert_eq!(erase(&h, 0, w.client(), "c"), Ok(()));
        w.end();
        h.assert_consistent();
    });
}

#[test]
fn with_one_lane_failing_an_erase_version_ends_and_the_next_runs_on_the_other() {
    model_within(1, || {
        let failing = Fate::Fail {
            quiet: true,
            after_turns: 0,
        };
        let h: H = History::new(Lanes::new(2, 1));
        let w = World::new(&[failing, Fate::Serve], 1, 1, &h);
        let other = w.client().clone();
        let a = h.clone();
        let t = spawn(move || ended(erase_version(&a, 1, &other, "a")));
        ended(erase_version(&h, 0, w.client(), "b"));
        t.join().unwrap();
        w.failed(0);
        assert_eq!(erase_version(&h, 0, w.client(), "c"), Ok(()));
        w.end();
        h.assert_consistent();
    });
}

#[test]
fn two_callers_share_one_buffer_with_locked_put() {
    model(|| {
        let h: H = History::new(Lanes::new(1, 1));
        let w = World::new(&[Fate::Serve], 2, 1, &h);
        let other = w.client().clone();
        let a = h.clone();
        let t = spawn(move || {
            let body = buffer_future(&a, 1, &other);
            let (stored, body) = put_locked(&a, 1, &other, "a", body, 100);
            assert_eq!(stored, Ok(()));
            give_back(&a, 1, body);
        });
        let body = buffer(&h, 0, w.client());
        let (stored, body) = put_locked(&h, 0, w.client(), "b", body, 100);
        assert_eq!(stored, Ok(()));
        give_back(&h, 0, body);
        t.join().unwrap();
        w.end();
        h.assert_consistent();
    });
}
