// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a refresher can be planned with.

use super::{RefresherConfig, RefresherError, RefresherSizes, Source};
use longshore_common::io::Limits;

#[test]
fn a_refresher_of_nobody_or_of_no_time_is_refused() {
    let limits = Limits::BASE.with_small_buffer_size(4096);
    let none = RefresherSizes::new(Source::Nodes(Vec::new()), 1 << 40);
    assert_eq!(
        RefresherConfig::plan(limits, none).err(),
        Some(RefresherError::Sizes)
    );
    let one = Source::Nodes(vec!["10.0.0.1:9000".parse().unwrap()]);
    let zero = RefresherSizes::new(one.clone(), 1 << 40).with_times(0, 1);
    assert_eq!(
        RefresherConfig::plan(limits, zero).err(),
        Some(RefresherError::Sizes)
    );
    let (planned, _) = RefresherConfig::plan(limits, RefresherSizes::new(one, 1 << 40)).unwrap();
    assert!(planned.sockets_max() > limits.sockets_max());
    assert!(planned.small_buffers() > limits.small_buffers());
}
