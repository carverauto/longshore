// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The pieces of a body relayed as it arrives.

use super::Streamed;

#[test]
fn a_body_goes_in_blocks_the_last_what_is_left() {
    let mut s = Streamed::new(2 * 1000 + 300, false);
    let mut lens = Vec::new();
    while s.before < s.total {
        let len = s.piece_len(1000);
        lens.push(len);
        s.before += u64::from(len);
    }
    assert_eq!(lens, [1000, 1000, 300]);
    // Longer than the 4 GiB a piece's length could say, each a block.
    let huge = Streamed::new(5 << 30, false);
    assert_eq!(huge.piece_len(16 << 20), 16 << 20);
}
