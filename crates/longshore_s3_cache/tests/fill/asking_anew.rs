// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A question about a path already sent, and the requests that come
//! after it: one that waits its turn is shared by every request that
//! comes while it waits; one sent is shared only by a request whose mode
//! takes the answer of a question sent then, and any other asks its own,
//! which sees what the origin holds after it came. A confirmation counts
//! from when its question was sent; and a question whose path was
//! learned anew meanwhile confirms only the object known now.

use super::confirming::{confirm, confirm_from, drive, hold, Held, THREE};
use super::drive::{parts, Drive};
use super::origin::{body, STEPS};
use super::sighting::{confirmed, object};
use longshore_common::io::Io;
use longshore_s3_cache::fill::{Failure, FillSizes, Outcome, Waiter, ANY_SENT, NONE_SENT};
use longshore_s3_cache::store::Path;

const CHANGED: Outcome = Outcome::Failed(Failure::Changed);

/// Step the backend, handing the fills nothing, until the origin has
/// taken a request more than `before`: the answer is on its way.
fn until_taken(d: &mut Drive, before: u64) {
    for _ in 0..STEPS {
        if d.w.server.requests() > before {
            return;
        }
        d.w.step();
    }
    panic!("the origin took nothing in {STEPS} steps");
}

/// Every answer, by tag.
fn sorted(d: &mut Drive) -> Vec<(u64, Outcome)> {
    let mut answers = d.settle();
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    answers
}

#[test]
fn a_request_after_a_confirmation_was_sent_asks_its_own_and_sees_the_change() {
    let mut d = drive();
    let held = hold(&mut d, "a", body(1, THREE));
    let before = d.w.server.requests();
    assert!(confirm(&mut d, "a", 1).is_ok());
    // The origin answers with the old object, and the object is stored
    // anew while the answer is on its way.
    until_taken(&mut d, before);
    let etag = d.w.put("a", &body(2, THREE));
    // A request that comes now takes no answer to a question asked
    // before it came: it asks its own, beside the first.
    assert!(confirm(&mut d, "a", 2).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (2, 2));
    assert_eq!(sorted(&mut d), [(1, Outcome::Filled), (2, CHANGED)]);
    // The first was free to see the old object; the second starts over
    // against the new one, which its own question taught the cache.
    let new = d.version("a").expect("the path, known anew");
    assert_ne!(new, held.version);
    assert_eq!(object(&d, "a"), Some((etag, THREE as u64)));
    assert_eq!(d.fills.counts().confirms(), 2);
}

#[test]
fn a_request_whose_mode_takes_an_answer_sent_before_it_came_joins() {
    let mut d = drive();
    let held = hold(&mut d, "a", body(1, THREE));
    let (before, sent) = (d.w.server.requests(), d.w.io.now_ns());
    assert!(confirm(&mut d, "a", 1).is_ok());
    until_taken(&mut d, before);
    let _: Vec<u8> = d.w.put("a", &body(2, THREE));
    // Under a mode that takes an answer of a question sent at `sent`,
    // or before: one question for both, of the object as it was.
    assert!(confirm_from(&mut d, "a", 2, sent).is_ok());
    assert!(confirm_from(&mut d, "a", 3, ANY_SENT).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 3));
    // Not under one that takes only an answer of a question sent later.
    assert!(confirm_from(&mut d, "a", 4, sent + 1).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (2, 4));
    let filled = Outcome::Filled;
    assert_eq!(
        sorted(&mut d),
        [(1, filled), (2, filled), (3, filled), (4, CHANGED)]
    );
    assert_ne!(d.version("a"), Some(held.version));
    assert_eq!(d.fills.counts().confirms(), 2);
}

#[test]
fn requests_that_come_while_a_confirmation_waits_its_turn_share_it() {
    let mut d = Drive::new(8, FillSizes::new(1, 64).with_room(2).with_attempts(1));
    let held = hold(&mut d, "a", body(3, THREE));
    let before = d.w.server.requests();
    // A block in flight, and a question behind it that two requests
    // wait for: it is sent after both came.
    assert!(d.want("a", 2, 1).is_ok());
    assert!(confirm(&mut d, "a", 2).is_ok() && confirm(&mut d, "a", 3).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.queued()), (1, 1));
    for _ in 0..STEPS {
        if d.fills.queued() == 0 {
            break;
        }
        d.turn();
    }
    // Sent: one more request asks its own, which waits its turn.
    assert_eq!((d.fills.in_flight(), d.fills.queued()), (1, 0));
    let sent = d.w.io.now_ns();
    assert!(confirm(&mut d, "a", 4).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.queued()), (1, 1));
    // And one after it shares that one.
    assert!(confirm(&mut d, "a", 5).is_ok());
    assert_eq!(d.fills.queued(), 1);
    let answers = sorted(&mut d);
    assert!(answers
        .iter()
        .all(|(_, outcome)| *outcome == Outcome::Filled));
    assert_eq!(answers.len(), 5);
    assert_eq!(d.w.server.requests(), before + 3, "a block, two questions");
    assert_eq!(d.fills.counts().confirms(), 2);
    assert!(confirmed(&d, "a") > sent && d.version("a") == Some(held.version));
}

#[test]
fn a_first_sight_already_sent_is_joined_as_the_mode_lets() {
    let mut d = drive();
    let _: Vec<u8> = d.w.put("a", &body(4, THREE));
    let before = d.w.server.requests();
    let path = Path::new(0, b"a");
    let sight = |drive: &mut Drive, tag, from| -> Waiter {
        let seen = drive
            .fills
            .sight_from(&mut parts(&mut drive.w), path, tag, from);
        drive.audit();
        seen.expect("a place to wait")
    };
    let _: Waiter = sight(&mut d, 1, NONE_SENT);
    until_taken(&mut d, before);
    let etag = d.w.put("a", &body(5, THREE));
    // Any time: it joins. None sent: it asks its own.
    let _: Waiter = sight(&mut d, 2, ANY_SENT);
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 2));
    let _: Waiter = sight(&mut d, 3, NONE_SENT);
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (2, 3));
    let filled = Outcome::Filled;
    assert_eq!(sorted(&mut d), [(1, filled), (2, filled), (3, filled)]);
    // The later question's answer is the new object, and it was judged
    // last.
    assert_eq!(object(&d, "a"), Some((etag, THREE as u64)));
    assert_eq!(d.fills.counts().sights(), 2);
}

#[test]
fn a_confirmation_counts_from_when_its_question_was_sent() {
    let mut d = drive();
    let held = hold(&mut d, "a", body(6, THREE));
    for _ in 0..3 {
        d.turn();
    }
    let sent = d.w.io.now_ns();
    assert!(held.confirmed < sent);
    assert!(confirm(&mut d, "a", 1).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Filled)]);
    assert!(d.w.io.now_ns() > sent, "the answer came later");
    assert_eq!(confirmed(&d, "a"), sent);
}

#[test]
fn a_question_that_waited_while_its_path_was_learned_anew_asks_of_it() {
    // Learned anew while the question waits its turn, as the origin has
    // it: the question confirms it, as of its sending.
    let mut d = Drive::new(8, FillSizes::new(1, 64).with_room(2).with_attempts(1));
    let held: Held = hold(&mut d, "a", body(7, THREE));
    assert!(d.want("a", 2, 1).is_ok() && confirm(&mut d, "a", 2).is_ok());
    let etag = d.w.put("a", &body(8, THREE));
    let (path, now) = (Path::new(0, b"a"), d.w.io.now_ns());
    let learned = d.w.store.learn(&mut d.w.x, path, (&etag, THREE as u64), 0);
    let newer = learned.expect("the store learns");
    assert_eq!(confirmed(&d, "a"), 0, "learned as never confirmed");
    // The block's fetch names the old version, and finds it changed; the
    // question is of the version known now.
    assert_eq!(sorted(&mut d), [(1, CHANGED), (2, CHANGED)]);
    assert_eq!(d.version("a"), Some(newer));
    assert!(confirmed(&d, "a") >= now);
    assert_ne!(newer, held.version);
}

#[test]
fn a_question_whose_path_was_learned_anew_in_flight_confirms_the_object_known_now() {
    // The origin has the object learned meanwhile: confirmed, as of the
    // question's sending.
    let mut d = drive();
    let _: Held = hold(&mut d, "a", body(9, THREE));
    let etag = d.w.put("a", &body(8, THREE));
    let (path, sent) = (Path::new(0, b"a"), d.w.io.now_ns());
    assert!(confirm(&mut d, "a", 1).is_ok());
    let learned = d.w.store.learn(&mut d.w.x, path, (&etag, THREE as u64), 0);
    let newer = learned.expect("the store learns");
    assert_eq!(d.settle(), [(1, CHANGED)]);
    assert_eq!((d.version("a"), confirmed(&d, "a")), (Some(newer), sent));
}
