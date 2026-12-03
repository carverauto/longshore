// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The queue of pieces fed and not yet sent.

use super::{Fed, FEED_MOST};
use longshore_common::io::BufId;

#[test]
fn pieces_leave_the_queue_in_the_order_fed_around_its_end() {
    let mut f = Fed::new(1 << 20);
    for round in 0..3u32 {
        for k in 0..FEED_MOST as u32 {
            let at = (usize::from(f.first) + usize::from(f.queued)) % FEED_MOST;
            f.queue[at] = Some((BufId::new(k), round * 10 + k));
            f.queued += 1;
        }
        for k in 0..FEED_MOST as u32 {
            assert_eq!(f.pop(), Some((BufId::new(k), round * 10 + k)));
        }
        assert_eq!(f.pop(), None);
    }
}
