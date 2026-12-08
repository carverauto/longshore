// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! The files and values the S3 store reads from its operator, any bytes:
//! a credentials file, a bearer token file, an account key in base64 and
//! a cluster's shard map. Never a panic; what each reads, written again
//! the way its tools write it, is read back the same; an account key is
//! read only from the one spelling base64 gives it; and a shard map,
//! however many nodes it holds, is written within `TEXT_MOST`.

use libfuzzer_sys::fuzz_target;
use longshore_crc::base64;
use longshore_s3::creds::Credentials;
use longshore_s3::shards::{Shards, TEXT_MOST};
use longshore_s3::sharedkey::{decode_key, KEY_MAX};

fn credentials(data: &[u8]) {
    if let Some(c) = Credentials::parse(data) {
        let mut file = format!(
            "[default]\naws_access_key_id = {}\naws_secret_access_key = {}\n",
            c.access_key(),
            c.secret_key()
        );
        if !c.session_token().is_empty() {
            file += &format!("aws_session_token = {}\n", c.session_token());
        }
        assert_eq!(Credentials::parse(file.as_bytes()), Some(c));
    }
    if let Some(c) = Credentials::parse_bearer(data) {
        assert!(c.access_key().is_empty());
        assert_eq!(
            Credentials::parse_bearer(c.secret_key().as_bytes()),
            Some(c)
        );
    }
}

fn account_key(data: &[u8]) {
    let Ok(text) = core::str::from_utf8(data) else {
        return;
    };
    let mut key = [0u8; KEY_MAX];
    if let Some(n) = decode_key(text, &mut key) {
        assert!(n <= KEY_MAX);
        let mut again = vec![0u8; n.div_ceil(3) * 4];
        let len = base64(&key[..n], &mut again);
        assert_eq!(&again[..len], data, "a key read from a second spelling");
    }
}

fn shard_map(data: &[u8]) {
    let Some(map) = Shards::read(data, None) else {
        return;
    };
    let mut text = vec![0u8; TEXT_MOST];
    let len = map.write(&mut text, false).expect("a map fits TEXT_MOST");
    let again = Shards::read(&text[..len], None).expect("a map written is read");
    assert_eq!(again, map);
    assert_eq!(again.version(), map.version());
    // Written for its own nodes, every address is left for the reader to
    // give.
    let len = map.write(&mut text, true).expect("a map fits TEXT_MOST");
    let own = Shards::read(&text[..len], None).expect("a map written is read");
    assert!(own.nodes().all(|n| n.addr().is_none()));
    assert_eq!(own.len(), map.len());
}

fuzz_target!(|data: &[u8]| {
    credentials(data);
    account_key(data);
    shard_map(data);
});
