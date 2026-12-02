// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A board on one thread, and under two real ones. Every interleaving of
//! a post and a read is in `tests/model`.

use super::{board, View};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// A read, which never waits long: on a thread of its own, so that a
/// read that does not return fails its test and does not hang it.
fn read<const N: usize>(view: &View<N>) -> [u64; N] {
    let (done, wait) = mpsc::channel();
    let view = view.clone();
    let _: std::thread::JoinHandle<()> = std::thread::spawn(move || {
        // The test has gone if nobody takes it.
        done.send(view.read()).unwrap_or_default();
    });
    wait.recv_timeout(Duration::from_secs(5))
        .expect("a read that does not return")
}

#[test]
fn a_read_gives_the_last_post() {
    let (mut post, view) = board::<3>();
    assert_eq!(read(&view), [0, 0, 0], "nothing posted yet");
    post.post(&[1, 2, 3]);
    assert_eq!(read(&view), [1, 2, 3]);
    assert_eq!(read(&view), [1, 2, 3], "as often as it is read");
    post.post(&[4, 5, u64::MAX]);
    assert_eq!(read(&view), [4, 5, u64::MAX]);
    // Every view reads the one board.
    let other = view.clone();
    post.post(&[7, 8, 9]);
    assert_eq!((read(&view), read(&other)), ([7, 8, 9], [7, 8, 9]));
}

#[test]
fn a_board_of_no_number_is_read_and_posted_to() {
    let (mut post, view) = board::<0>();
    post.post(&[]);
    assert_eq!(read(&view), [0u64; 0]);
}

#[test]
fn a_read_beside_a_thread_that_posts_is_of_one_post() {
    // Posts whose numbers are all the same, each one higher: a read that
    // mixed two posts would hold two numbers, and one that went back
    // would be lower than the one before.
    let (mut post, view) = board::<8>();
    let posts = 20_000u64;
    let poster = std::thread::spawn(move || {
        for n in 1..=posts {
            post.post(&[n; 8]);
        }
    });
    // The reader on a thread of its own, so that a read that never
    // returns fails the test and does not hang it.
    let (done, wait) = mpsc::channel();
    let reader = view.clone();
    let _: std::thread::JoinHandle<()> = std::thread::spawn(move || {
        let (mut last, deadline) = (0, Instant::now() + Duration::from_secs(10));
        let mut whole = true;
        while last < posts && Instant::now() < deadline {
            let seen = reader.read();
            // Of one post, and never of an earlier one than the last.
            whole &= seen.iter().all(|n| *n == seen[0]) && seen[0] >= last;
            last = seen[0];
        }
        done.send((whole, last)).unwrap_or_default();
    });
    let read_all = wait.recv_timeout(Duration::from_secs(20));
    assert_eq!(
        read_all,
        Ok((true, posts)),
        "every read whole, up to the last post"
    );
    poster.join().unwrap();
    assert_eq!(read(&view), [posts; 8]);
}
