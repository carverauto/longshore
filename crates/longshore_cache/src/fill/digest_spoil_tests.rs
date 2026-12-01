// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A spoiled sight is in the digest: its answer is not learned.

use super::*;

#[test]
fn a_spoiled_sight_digests_apart_from_one_that_is_not() {
    let sight = digest_of(&busy().0);
    let spoiled = changed(|f| f.slots[1].spoiled = true);
    assert_ne!(spoiled, sight);
    assert_eq!(changed(|f| f.slots[1].spoiled = true), spoiled);
}
