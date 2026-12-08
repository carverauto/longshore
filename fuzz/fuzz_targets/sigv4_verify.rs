// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! A request head from any client, verified as a server verifies SigV4:
//! never a panic, and every refusal one of `VerifyError`'s. The server is
//! taken to be of the region and service the request claims, and its
//! clock to read the request's own date, so that verification goes as
//! far as the bytes let it. A secret longer than `SECRET_MAX` is refused
//! whatever the head; bytes no signer could have made never verify.
//!
//! The first byte is the length of the secret; the rest is the head.

use libfuzzer_sys::fuzz_target;
use longshore_http_client::head::parse_request;
use longshore_s3::sigv4::verify::{claim, verify, Head, Received, VerifyError, SECRET_MAX};
use longshore_s3::time::parse_amz_date;

fuzz_target!(|data: &[u8]| {
    let Some((&room, buf)) = data.split_first() else {
        return;
    };
    let Ok(Some(head)) = parse_request(buf, 16_384) else {
        return;
    };
    let received = Received::new(&head, buf);
    let Ok(claimed) = claim(&received) else {
        return;
    };
    let now = received
        .header("x-amz-date", 0)
        .and_then(parse_amz_date)
        .unwrap_or(0);
    let secret = "k".repeat(usize::from(room));
    let (region, service) = (claimed.region(), claimed.service());
    let verdict = verify(&received, &claimed, &secret, region, service, now);
    if secret.len() > SECRET_MAX {
        assert_eq!(verdict, Err(VerifyError::TooLarge));
    }
    // The signature is the fuzzer's: that it is the one the secret makes
    // would be a collision of HMAC-SHA256.
    assert!(verdict.is_err(), "verified a signature no secret made");
    // A server of another region refuses it before reading further.
    let other = format!("{region}x");
    assert_eq!(
        verify(&received, &claimed, &secret, &other, service, now),
        Err(VerifyError::WrongScope)
    );
});
