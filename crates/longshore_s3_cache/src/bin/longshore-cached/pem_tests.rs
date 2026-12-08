// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

use super::{base64, blocks};

#[test]
fn base64_reads_with_and_without_padding() {
    assert_eq!(base64("aGVsbG8=").unwrap(), b"hello");
    assert_eq!(base64("aGVsbG8h").unwrap(), b"hello!");
    assert_eq!(base64("aGk=").unwrap(), b"hi");
    assert_eq!(base64("a"), None);
    assert_eq!(base64("a*==").map(|_| ()), None);
}

#[test]
fn each_block_is_read_in_order() {
    let text = "junk\n-----BEGIN CERTIFICATE-----\naGVs\nbG8=\n-----END CERTIFICATE-----\n\
                -----BEGIN PRIVATE KEY-----\naGk=\n-----END PRIVATE KEY-----\n";
    assert_eq!(
        blocks(text).unwrap(),
        vec![b"hello".to_vec(), b"hi".to_vec()]
    );
    assert_eq!(
        blocks("-----BEGIN X-----\naGk=\n"),
        None,
        "a block that does not end"
    );
}

#[test]
fn a_block_that_begins_inside_another_is_refused() {
    let text = "-----BEGIN CERTIFICATE-----\naGVs\n\
                -----BEGIN PRIVATE KEY-----\naGk=\n-----END PRIVATE KEY-----\n";
    assert_eq!(blocks(text), None, "the certificate never ends");
}
