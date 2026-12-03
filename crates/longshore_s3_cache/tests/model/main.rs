// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `loom` model tests of what more than one thread reaches in a cache: the
//! stop asked through a [`Stopper`] by any thread and seen by the thread
//! that drives the cache, and the counts a shard posts on a board for
//! another thread to read.
//!
//! Each test records every call it makes and what it got, and fails unless
//! some order of those calls, each run alone on a flag raised once, gives
//! every result observed, with one allowance: a look that finds no stop
//! may come after a pull that has already returned on another thread.
//! Nothing orders the two threads then, and the model checker gives the
//! looking thread the flag as it last knew it (loom treats even `SeqCst`
//! so). What a cache relies on is checked without the allowance: a thread
//! that the pull woke finds the stop, and a stop found is never lost.

#![cfg(longshore_model)]

use longshore_common::io::Wake;
use longshore_s3_cache::board::board;
use longshore_s3_cache::Stopper;
use loom::sync::atomic::{AtomicUsize, Ordering};
use stateright::semantics::SequentialSpec;
use std::sync::Arc;

#[cfg(test)]
#[path = "../../../longshore_common/tests/explore/history.rs"]
mod history;

use history::History;

/// One call on a stopper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    Stop,
    Asked,
}

/// What a call on a stopper returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Got {
    /// `stop`: whether it was the first to ask.
    First(bool),
    /// `asked`.
    Is(bool),
}

/// The reference a stopper is judged against: a flag raised once.
#[derive(Clone, Debug, Default)]
struct Flag {
    raised: bool,
}

impl SequentialSpec for Flag {
    type Op = Call;
    type Ret = Got;

    fn invoke(&mut self, op: &Call) -> Got {
        match op {
            Call::Stop => Got::First(!core::mem::replace(&mut self.raised, true)),
            Call::Asked => Got::Is(self.raised),
        }
    }

    /// As `invoke`, except that a look may find no stop at any time.
    fn is_valid_step(&mut self, op: &Call, ret: &Got) -> bool {
        if (*op, *ret) == (Call::Asked, Got::Is(false)) {
            return true;
        }
        self.invoke(op) == *ret
    }
}

/// A backend's waker, which counts its wakes where the model checker sees
/// them.
struct Woken(AtomicUsize);

impl Wake for Woken {
    fn wake(&self) {
        let _: usize = self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// Run `f` in every interleaving `loom` reaches within `bound`
/// preemptions; how many it ran.
#[cfg(test)]
fn model(bound: usize, f: impl Fn() + Send + Sync + 'static) -> usize {
    let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = runs.clone();
    let mut b = loom::model::Builder::new();
    b.preemption_bound = Some(bound);
    b.check(move || {
        let _: usize = counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        f();
    });
    runs.load(std::sync::atomic::Ordering::Relaxed)
}

type H = Arc<History<Flag>>;

#[cfg(test)]
fn stop(h: &H, thread: usize, stopper: &Stopper) -> bool {
    h.record(thread, Call::Stop, || {
        let first = stopper.stop();
        (first, Got::First(first))
    })
}

#[cfg(test)]
fn asked(h: &H, thread: usize, stopper: &Stopper) -> bool {
    h.record(thread, Call::Asked, || {
        let is = stopper.asked();
        (is, Got::Is(is))
    })
}

#[test]
fn two_threads_pull_while_the_caches_thread_looks() {
    let runs = model(3, || {
        let h = History::new(Flag::default());
        let woken = Arc::new(Woken(AtomicUsize::new(0)));
        let stopper = Stopper::new(Some(woken.clone()));
        let pulls: Vec<_> = (1..=2)
            .map(|thread| {
                let (h, stopper) = (h.clone(), stopper.clone());
                loom::thread::spawn(move || stop(&h, thread, &stopper))
            })
            .collect();
        // The cache's thread polls as the pulls land: once asked, always
        // asked.
        let seen = [asked(&h, 0, &stopper), asked(&h, 0, &stopper)];
        assert!(!seen[0] || seen[1], "a stop seen and then not: {seen:?}");
        let first: Vec<bool> = pulls.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(
            first.iter().filter(|f| **f).count(),
            1,
            "one was first: {first:?}"
        );
        assert!(asked(&h, 0, &stopper));
        assert_eq!(
            woken.0.load(Ordering::SeqCst),
            1,
            "the backend is woken once"
        );
        h.assert_consistent();
    });
    assert!(runs > 10, "{runs} interleavings");
}

#[test]
fn a_thread_woken_by_a_pull_finds_the_stop_asked() {
    // The cache's thread sleeps in its backend until woken, then polls: the
    // wake must not come before the request can be seen, or the thread
    // would find nothing and sleep again, for good.
    let runs = model(3, || {
        let woken = Arc::new(Woken(AtomicUsize::new(0)));
        let stopper = Stopper::new(Some(woken.clone()));
        let puller = stopper.clone();
        let pull = loom::thread::spawn(move || puller.stop());
        while woken.0.load(Ordering::SeqCst) == 0 {
            loom::thread::yield_now();
        }
        assert!(stopper.asked(), "woken before the stop could be seen");
        assert!(pull.join().unwrap());
    });
    assert!(runs > 1, "{runs} interleavings");
}

#[test]
fn a_stopper_with_no_waker_is_only_the_flag() {
    let runs = model(3, || {
        let h = History::new(Flag::default());
        let stopper = Stopper::new(None);
        let (other_h, other) = (h.clone(), stopper.clone());
        let pull = loom::thread::spawn(move || stop(&other_h, 1, &other));
        let mine = stop(&h, 0, &stopper);
        assert_ne!(mine, pull.join().unwrap(), "exactly one was first");
        assert!(asked(&h, 0, &stopper));
        h.assert_consistent();
    });
    assert!(runs > 1, "{runs} interleavings");
}

/// One call on a board whose every number is the same: the number posted,
/// or a read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BoardCall {
    Post(u64),
    Read,
}

/// What a call on a board returned: for a read, the number it gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BoardGot {
    Posted,
    Read(u64),
}

/// The reference a board is judged against: the last number posted, each
/// higher than the one before.
#[derive(Clone, Debug, Default)]
struct Posted {
    last: u64,
}

impl SequentialSpec for Posted {
    type Op = BoardCall;
    type Ret = BoardGot;

    fn invoke(&mut self, op: &BoardCall) -> BoardGot {
        match op {
            BoardCall::Post(n) => {
                self.last = *n;
                BoardGot::Posted
            }
            BoardCall::Read => BoardGot::Read(self.last),
        }
    }

    /// As `invoke`, except that a read may give an earlier post: nothing
    /// orders a reading thread after a post another thread has just made,
    /// and it may still be given what it knew. What a reader relies on is
    /// asserted beside this: a read is of one post, a reader's reads
    /// never go back, and a reader ordered after a post sees it.
    fn is_valid_step(&mut self, op: &BoardCall, ret: &BoardGot) -> bool {
        if let (BoardCall::Read, BoardGot::Read(n)) = (op, ret) {
            return *n <= self.last;
        }
        self.invoke(op) == *ret
    }
}

/// A read of `view`, recorded: the one number it gave, every number of a
/// post being the same.
#[cfg(test)]
fn read<const N: usize>(
    h: &Arc<History<Posted>>,
    thread: usize,
    view: &longshore_s3_cache::board::View<N>,
) -> u64 {
    h.record(thread, BoardCall::Read, || {
        let numbers = view.read();
        assert!(
            numbers.iter().all(|n| *n == numbers[0]),
            "a read of two posts: {numbers:?}"
        );
        (numbers[0], BoardGot::Read(numbers[0]))
    })
}

#[test]
fn a_board_read_while_it_is_posted_to_gives_one_post_whole() {
    let runs = model(3, || {
        let h = History::new(Posted::default());
        let (mut post, view) = board::<2>();
        let poster_h = h.clone();
        let poster = loom::thread::spawn(move || {
            for n in 1..=2 {
                poster_h.record(1, BoardCall::Post(n), || {
                    post.post(&[n; 2]);
                    ((), BoardGot::Posted)
                });
            }
        });
        let seen = [read(&h, 0, &view), read(&h, 0, &view)];
        assert!(seen[0] <= seen[1], "a read that went back: {seen:?}");
        poster.join().unwrap();
        // Ordered after the last post: it is the one read.
        assert_eq!(read(&h, 0, &view), 2);
        h.assert_consistent();
    });
    assert!(runs > 10, "{runs} interleavings");
}

#[test]
fn two_threads_read_a_board_while_it_is_posted_to() {
    let runs = model(2, || {
        let h = History::new(Posted::default());
        let (mut post, view) = board::<2>();
        let (other_h, other) = (h.clone(), view.clone());
        let reader = loom::thread::spawn(move || read(&other_h, 2, &other));
        let poster_h = h.clone();
        let poster = loom::thread::spawn(move || {
            poster_h.record(1, BoardCall::Post(1), || {
                post.post(&[1; 2]);
                ((), BoardGot::Posted)
            });
        });
        let mine = read(&h, 0, &view);
        let theirs = reader.join().unwrap();
        poster.join().unwrap();
        assert!(mine <= 1 && theirs <= 1);
        assert_eq!(read(&h, 0, &view), 1);
        h.assert_consistent();
    });
    assert!(runs > 10, "{runs} interleavings");
}
