// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a read relayed without caching asks the origin for.

use super::{client_query, range_of, RANGE_MOST};
use crate::fill::judge::Asked;
use longshore_s3::sigv4::verify::QUERY_TEXT_MAX;

fn query(target: &str, block: bool) -> String {
    let head = format!("GET {target} HTTP/1.1\r\nHost: h\r\n\r\n");
    let mut out = [0u8; QUERY_TEXT_MAX];
    let n = client_query(head.as_bytes(), 8192, block, &mut out).expect("a query");
    String::from_utf8(out[..n].to_vec()).expect("text")
}

#[test]
fn the_query_goes_as_written_but_a_blocks_names_no_part() {
    let target = "/b/k?versionId=v%2B1&partNumber=2&response-content-type=a%2Fb";
    assert_eq!(
        query(target, false),
        "versionId=v%2B1&partNumber=2&response-content-type=a%2Fb"
    );
    assert_eq!(
        query(target, true),
        "versionId=v%2B1&response-content-type=a%2Fb"
    );
    assert_eq!(query("/b/k", true), "");
    assert_eq!(query("/b/k?partNumber=3", true), "");
}

#[test]
fn a_block_is_asked_for_by_its_bytes() {
    let asked = Asked {
        first: 1 << 20,
        len: 1 << 20,
        size: 5 << 20,
        whole: false,
    };
    let mut out = [0u8; RANGE_MOST];
    assert_eq!(range_of(asked, &mut out), "bytes=1048576-2097151");
}
