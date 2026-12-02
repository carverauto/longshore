// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Numbers one thread posts for other threads to read: what a shard
//! counts, read by the thread that reports it.
//!
//! A shard shares nothing, and a set's counts are plain numbers its own
//! thread reads. A program that reports them from another thread has the
//! shard post them here, as often as it likes, and reads them there. A
//! read gives the numbers of one post, whole: never some of one post and
//! some of the next, so that counts that add up when they are posted add
//! up when they are read.
//!
//! Posting never waits and takes no lock: a number that says a post is
//! in progress, the numbers, and that number again. A read that meets a
//! post in progress reads again. The atomics are
//! `longshore_mailbox::sync`'s, which `--cfg longshore_model` swaps for
//! the model checker's (`tests/model`).

use longshore_mailbox::sync::{yield_now, AtomicU64, Ordering};
use std::sync::Arc;

/// What a [`Post`] and its [`View`]s share.
struct Board<const N: usize> {
    /// Twice the posts made, and one more while one is being made.
    turn: AtomicU64,
    numbers: [AtomicU64; N],
}

/// The end of a board that posts: one, for the thread whose numbers they
/// are.
pub struct Post<const N: usize> {
    board: Arc<Board<N>>,
}

/// An end of a board that reads. Cloned freely and sent to any thread.
#[derive(Clone)]
pub struct View<const N: usize> {
    board: Arc<Board<N>>,
}

/// A board of `N` numbers, each 0 until the first post: the end that
/// posts, and one that reads.
#[must_use]
pub fn board<const N: usize>() -> (Post<N>, View<N>) {
    let board = Arc::new(Board {
        turn: AtomicU64::new(0),
        numbers: core::array::from_fn(|_| AtomicU64::new(0)),
    });
    let post = Post {
        board: Arc::clone(&board),
    };
    (post, View { board })
}

impl<const N: usize> Post<N> {
    /// Post `numbers`: every read that starts after this returns gives
    /// them, or those of a later post. Never waits.
    pub fn post(&mut self, numbers: &[u64; N]) {
        let board = &*self.board;
        // Only this end writes the turn. Each number is written after the
        // turn says a post is in progress and read by a reader that then
        // looks at the turn again: a reader that saw any number of this
        // post sees the turn has moved.
        let turn = board.turn.load(Ordering::Relaxed);
        board.turn.store(turn + 1, Ordering::Release);
        for (slot, number) in board.numbers.iter().zip(numbers) {
            slot.store(*number, Ordering::Release);
        }
        board.turn.store(turn + 2, Ordering::Release);
    }
}

impl<const N: usize> View<N> {
    /// The numbers of the last post, or of one made while this ran: all
    /// of one post. Takes no lock; reads again while a post is being
    /// made.
    #[must_use]
    pub fn read(&self) -> [u64; N] {
        let board = &*self.board;
        loop {
            let before = board.turn.load(Ordering::Acquire);
            if before.is_multiple_of(2) {
                let numbers = core::array::from_fn(|i| board.numbers[i].load(Ordering::Acquire));
                if board.turn.load(Ordering::Acquire) == before {
                    return numbers;
                }
            }
            yield_now();
        }
    }
}

#[cfg(test)]
#[path = "board_tests.rs"]
mod tests;
