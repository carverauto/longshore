// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A board on one thread, and under two real ones. Every interleaving of
//! a post and a read is in `tests/model`.

use super::board;

#[test]
fn a_read_gives_the_last_post() {
    let (mut post, view) = board::<3>();
    assert_eq!(view.read(), [0, 0, 0], "nothing posted yet");
    post.post(&[1, 2, 3]);
    assert_eq!(view.read(), [1, 2, 3]);
    assert_eq!(view.read(), [1, 2, 3], "as often as it is read");
    post.post(&[4, 5, u64::MAX]);
    assert_eq!(view.read(), [4, 5, u64::MAX]);
    // Every view reads the one board.
    let other = view.clone();
    post.post(&[7, 8, 9]);
    assert_eq!((view.read(), other.read()), ([7, 8, 9], [7, 8, 9]));
}

#[test]
fn a_board_of_no_number_is_read_and_posted_to() {
    let (mut post, view) = board::<0>();
    post.post(&[]);
    assert_eq!(view.read(), [0u64; 0]);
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
    let mut last = 0;
    while last < posts {
        let read = view.read();
        assert!(read.iter().all(|n| *n == read[0]), "of two posts: {read:?}");
        assert!(read[0] >= last, "{} after {last}", read[0]);
        last = read[0];
    }
    poster.join().unwrap();
    assert_eq!(view.read(), [posts; 8]);
}
