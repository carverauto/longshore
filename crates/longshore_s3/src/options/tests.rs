// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

use super::*;

fn wire(o: &Options, prefix: &'static str) -> Vec<String> {
    o.headers(prefix)
        .map(|(p, n, v)| format!("{p}{n}: {v}"))
        .collect()
}

#[test]
fn headers_come_out_as_each_vendor_names_them() {
    let o = Options::new()
        .content_type("text/plain; charset=utf-8")
        .and_then(|o| o.metadata("Owner", "team a"))
        .and_then(|o| o.storage_class("STANDARD_IA"))
        .and_then(|o| o.header("X-Amz-Server-Side-Encryption", "AES256"))
        .unwrap();
    assert_eq!(
        wire(&o, "x-amz-"),
        [
            "content-type: text/plain; charset=utf-8",
            "x-amz-meta-owner: team a",
            "x-amz-storage-class: STANDARD_IA",
            "x-amz-server-side-encryption: AES256",
        ]
    );
    assert_eq!(wire(&o, "x-goog-")[1], "x-goog-meta-owner: team a");
    assert!(Options::new().is_empty() && !o.is_empty());
}

#[test]
fn refuses_what_would_break_a_request() {
    let o = Options::new();
    assert!(o.header("host", "elsewhere").is_none());
    assert!(o.header("Authorization", "x").is_none());
    assert!(o.header("x-amz-date", "x").is_none());
    assert!(o.header("bad name", "x").is_none());
    assert!(o.header("", "x").is_none());
    assert!(o.metadata("a:b", "x").is_none());
    assert!(o.content_type("text/plain\r\nx-evil: 1").is_none());
    assert!(o.metadata("k", "a\u{1}b").is_none());
    // Text past ASCII is text: a store keeps it.
    assert!(o.metadata("k", "caf\u{e9}").is_some());
    // The same header twice.
    let once = o.content_type("a/b").unwrap();
    assert!(once.content_type("c/d").is_none());
    assert!(once.header("Content-Type", "c/d").is_none());
    let meta = o.metadata("k", "1").unwrap();
    assert!(meta.metadata("K", "2").is_none());
}

#[test]
fn refuses_what_does_not_fit() {
    let mut o = Options::new();
    for k in 0..OPTIONS_MAX {
        o = o.metadata(&format!("k{k}"), "v").unwrap();
    }
    assert!(o.metadata("one-more", "v").is_none());
    let long = "v".repeat(OPTIONS_BYTES);
    assert!(Options::new().metadata("k", &long).is_none());
    assert!(Options::new()
        .metadata("k", &long[..OPTIONS_BYTES - 6])
        .is_some());
    assert!(Options::new().header(&"n".repeat(NAME_MAX), "v").is_none());
}

/// There is one way to say each thing. A header given by name may not
/// repeat one given through `metadata` or `storage_class`, in either order
/// and for either vendor's prefix: the request would carry it twice, and a
/// store takes one of the two or refuses both.
#[test]
fn a_header_given_by_name_may_not_repeat_one_given_by_its_method() {
    let with_metadata = Options::new().metadata("owner", "a").unwrap();
    assert!(with_metadata.header("x-amz-meta-owner", "b").is_none());
    assert!(with_metadata.header("X-Goog-Meta-Owner", "b").is_none());
    assert!(with_metadata.header("x-amz-meta-other", "b").is_some());
    let with_class = Options::new().storage_class("STANDARD").unwrap();
    assert!(with_class
        .header("x-amz-storage-class", "GLACIER")
        .is_none());
    assert!(with_class
        .header("x-goog-storage-class", "COLDLINE")
        .is_none());
    // The other order.
    let by_name = Options::new().header("x-amz-meta-owner", "b").unwrap();
    assert!(by_name.metadata("owner", "a").is_none());
    assert!(by_name.metadata("other", "a").is_some());
    let by_class = Options::new()
        .header("x-goog-storage-class", "COLDLINE")
        .unwrap();
    assert!(by_class.storage_class("STANDARD").is_none());
    // A name that only resembles one is its own header.
    let o = Options::new()
        .metadata("owner", "a")
        .and_then(|o| o.header("meta-owner", "c"))
        .and_then(|o| o.header("x-other-meta-owner", "d"))
        .expect("different headers");
    assert_eq!(
        wire(&o, "x-amz-"),
        [
            "x-amz-meta-owner: a",
            "meta-owner: c",
            "x-other-meta-owner: d"
        ]
    );
}

/// The headers the store would add itself for a request (a checksum, the
/// checksum asked for when an upload begins or an object is read, a
/// condition) are a client's to give: one given replaces the store's own.
#[test]
fn the_headers_a_store_would_set_itself_may_be_given() {
    let mut o = Options::new();
    for (name, value) in [
        ("x-amz-checksum-algorithm", "SHA256"),
        ("x-amz-checksum-type", "COMPOSITE"),
        ("X-Amz-Checksum-Mode", "ENABLED"),
        ("If-None-Match", "*"),
        ("if-match", "\"e\""),
        ("x-amz-server-side-encryption", "aws:kms"),
    ] {
        o = o.header(name, value).expect(name);
    }
    assert_eq!(o.plain("if-none-match"), Some("*"));
    assert_eq!(o.plain("x-amz-checksum-mode"), Some("ENABLED"));
    assert!(!o.carries_checksum(), "asking about checksums carries none");
    assert!(!o.carries_amz_checksum());
    let md5 = Options::new()
        .header("Content-MD5", "1B2M2Y8AsgTpgAmY7PhCfg==")
        .unwrap();
    assert!(md5.carries_checksum());
    assert!(!md5.carries_amz_checksum());
    for value in [
        "x-amz-checksum-crc32",
        "x-amz-checksum-crc64nvme",
        "x-amz-checksum-sha1",
    ] {
        let with = Options::new().header(value, "AAAAAA==").unwrap();
        assert!(with.carries_checksum(), "{value}");
        assert!(with.carries_amz_checksum(), "{value}");
    }
    // A name given through a method is not found by its full name.
    let meta = Options::new().metadata("a", "b").unwrap();
    assert_eq!(meta.plain("x-amz-meta-a"), None);
}

/// What a relay must leave out: the headers of one connection, and the
/// ones the client signs and frames every request with itself.
#[test]
fn hop_by_hop_and_signing_headers_are_reserved() {
    for name in [
        "Connection",
        "Keep-Alive",
        "TE",
        "Trailer",
        "Transfer-Encoding",
        "Upgrade",
        "Proxy-Authorization",
        "Expect",
        "X-Amz-Date",
        "X-Amz-Content-Sha256",
        "x-amz-security-token",
        "Authorization",
    ] {
        assert!(is_reserved(name), "{name}");
        assert!(Options::new().header(name, "x").is_none(), "{name}");
    }
    for name in [
        "content-md5",
        "x-amz-copy-source-if-match",
        "x-amz-acl",
        "expires",
    ] {
        assert!(!is_reserved(name), "{name}");
    }
}

/// Values are equal and hash alike by what they hold, not by the bytes
/// left behind; copying one copies what it holds.
#[test]
fn a_value_is_what_it_holds() {
    let a = Options::new().content_type("a/b").unwrap();
    let mut b = Options::new()
        .header("x-amz-meta-long", &"v".repeat(500))
        .unwrap();
    b.clear();
    assert!(b.is_empty());
    b.assign(&a);
    assert_eq!(a, b);
    let hash = |o: &Options| {
        use core::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        o.hash(&mut h);
        h.finish()
    };
    assert_eq!(hash(&a), hash(&b));
    assert_ne!(a, Options::new());
    assert_eq!(format!("{a:?}"), r#"[("", "content-type", "a/b")]"#);
    assert_eq!((a.len(), Options::new().len()), (1, 0));
}

#[test]
fn every_reserved_name_is_refused_in_any_case() {
    for name in RESERVED {
        assert!(Options::new().header(name, "x").is_none(), "{name}");
        assert!(
            Options::new()
                .header(&name.to_ascii_uppercase(), "x")
                .is_none(),
            "{name} in capitals"
        );
    }
}

#[test]
fn names_and_values_at_their_limits() {
    // A name leaves room for the vendor's prefix where it is built.
    let longest = NAME_MAX - 7;
    assert!(Options::new().header(&"n".repeat(longest), "v").is_some());
    assert!(Options::new()
        .header(&"n".repeat(longest + 1), "v")
        .is_none());
    // "meta-" counts towards a metadata name.
    assert!(Options::new()
        .metadata(&"n".repeat(longest - 5), "v")
        .is_some());
    assert!(Options::new()
        .metadata(&"n".repeat(longest - 4), "v")
        .is_none());
    // Names and values share the bytes: "meta-k" is six of them.
    assert!(Options::new()
        .metadata("k", &"v".repeat(OPTIONS_BYTES - 6))
        .is_some());
    assert!(Options::new()
        .metadata("k", &"v".repeat(OPTIONS_BYTES - 5))
        .is_none());
    // An empty value is a value; a tab is allowed inside one, a control
    // character is not.
    let o = Options::new().header("x-empty", "").unwrap();
    assert_eq!(wire(&o, "x-amz-"), ["x-empty: "]);
    assert!(Options::new().header("x-tab", "a\tb").is_some());
    for bad in ["a\nb", "a\rb", "a\0b", "a\u{7f}b", "a\u{1b}b"] {
        assert!(Options::new().header("x-bad", bad).is_none(), "{bad:?}");
    }
    // A refusal leaves the value it was asked of as it was.
    let typed = Options::new().content_type("a/b").unwrap();
    assert!(typed.header("bad name", "x").is_none());
    assert_eq!(wire(&typed, "x-amz-"), ["content-type: a/b"]);
}

#[test]
fn object_lock_helpers_emit_plain_amz_headers() {
    let o = Options::new()
        .bypass_governance_retention(false)
        .and_then(|o| o.bypass_governance_retention(true))
        .and_then(|o| o.object_lock_mode(ObjectLockMode::Compliance))
        .and_then(|o| o.object_lock_retain_until_date(1_794_441_600))
        .and_then(|o| o.object_lock_legal_hold(LegalHold::On))
        .unwrap();

    let expected = [
        "x-amz-bypass-governance-retention: true",
        "x-amz-object-lock-mode: COMPLIANCE",
        "x-amz-object-lock-retain-until-date: 2026-11-12T00:00:00Z",
        "x-amz-object-lock-legal-hold: ON",
    ];
    assert_eq!(wire(&o, "x-amz-"), expected);
    // Naming::Plain keeps x-amz-* intact even under GCS vendor prefix.
    assert_eq!(wire(&o, "x-goog-"), expected);
    assert_eq!(o.plain("x-amz-object-lock-mode"), Some("COMPLIANCE"));
    assert_eq!(
        o.plain("x-amz-object-lock-retain-until-date"),
        Some("2026-11-12T00:00:00Z")
    );
    assert_eq!(o.plain("x-amz-object-lock-legal-hold"), Some("ON"));
    assert_eq!(o.plain("x-amz-bypass-governance-retention"), Some("true"));
    // Duplicates are refused.
    assert!(o.object_lock_mode(ObjectLockMode::Governance).is_none());
    assert!(o.header("x-amz-object-lock-legal-hold", "OFF").is_none());
    assert!(o.bypass_governance_retention(true).is_none());
}

#[test]
fn object_lock_retain_until_date_refuses_instants_past_year_9999() {
    let last = crate::time::ISO8601_MAX_SECS;
    let at_max = Options::new().object_lock_retain_until_date(last).unwrap();
    assert_eq!(
        at_max.plain("x-amz-object-lock-retain-until-date"),
        Some("9999-12-31T23:59:59Z")
    );
    assert!(Options::new()
        .object_lock_retain_until_date(last + 1)
        .is_none());
    assert!(Options::new()
        .object_lock_retain_until_date(u64::MAX)
        .is_none());
}
