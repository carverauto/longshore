// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The queue against the standard library's.

use super::Fifo;
use std::collections::VecDeque;

#[test]
fn what_goes_in_first_comes_out_first() {
    let mut q = Fifo::new(3, 0u32);
    assert_eq!((q.len(), q.pop()), (0, None));
    assert!(q.push(7) && q.push(8) && q.push(9));
    assert!(!q.push(10), "full");
    assert_eq!(q.len(), 3);
    assert_eq!((q.pop(), q.pop()), (Some(7), Some(8)));
    assert!(q.push(11) && q.push(12), "round the end");
    assert_eq!((q.pop(), q.pop(), q.pop()), (Some(9), Some(11), Some(12)));
    assert_eq!((q.len(), q.pop()), (0, None));
}

#[test]
fn a_queue_of_no_place_takes_nothing() {
    let mut q = Fifo::new(0, 0u8);
    assert!(!q.push(1));
    assert_eq!((q.len(), q.pop()), (0, None));
}

#[test]
fn a_queue_agrees_with_a_deque_whatever_is_pushed_and_popped() {
    let mut q = Fifo::new(5, 0u64);
    let mut model = VecDeque::new();
    let mut state = 0x9e37_79b9u64;
    for round in 0..2_000u64 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        if state.is_multiple_of(3) {
            assert_eq!(q.pop(), model.pop_front(), "round {round}");
        } else {
            let fits = model.len() < 5;
            assert_eq!(q.push(round), fits, "round {round}");
            if fits {
                model.push_back(round);
            }
        }
        assert_eq!(q.len(), model.len());
    }
}
