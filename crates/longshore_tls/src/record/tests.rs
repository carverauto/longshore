// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

use super::*;

#[test]
fn clearing_wipes_the_key_schedule_not_just_the_flag() {
    // The providers keyed from raw bytes; rustls's keys come from a handshake.
    let providers = [Provider::AwsLc, Provider::Ring]
        .into_iter()
        .filter(|p| p.compiled());
    for provider in providers {
        for (suite, key) in [
            (Suite::Aes128Gcm, &[0x5a; 32][..16]),
            (Suite::Aes256Gcm, &[0x5a; 32][..]),
        ] {
            let mut d = Direction::new();
            assert!(!d.holds_key_material());
            assert_eq!(d.provider(), None);
            d.set_keys_with(provider, suite, key, &[7; 12], 0).unwrap();
            let secret = [0xabu8; 48];
            d.set_traffic_secret(suite, &secret[..suite.secret_len()])
                .unwrap();
            assert!(d.can_update_keys());
            d.update_keys().unwrap();
            assert_eq!(d.key_updates(), 1);
            assert!(d.holds_key_material());
            assert_eq!(d.provider(), Some(provider));
            d.clear();
            assert!(
                !d.holds_key_material(),
                "{provider:?} {suite:?}: key material left behind"
            );
            assert!(!d.can_update_keys());
            assert_eq!(d.key_updates(), 0);
            assert_eq!(d.provider(), None);
            assert_eq!(d.seal(23, b"x", &mut [0u8; 64]), Err(RecordError::BadKey));
        }
    }
}

/// A connection is retired well before its keys reach the hard limit,
/// and not before it has carried any record.
#[test]
fn retirement_comes_before_the_limit_of_records_and_after_none() {
    // RFC 8446 section 5.5: AES-GCM keys protect at most 2^24.5 records;
    // the design stops at 2^24 and retires the connection at 2^23.
    assert_eq!(KEY_RECORDS_MAX, 1 << 24);
    assert_eq!(KEY_RECORDS_RETIRE, 1 << 23);
    assert!((1..KEY_RECORDS_MAX).contains(&KEY_RECORDS_RETIRE));
}
