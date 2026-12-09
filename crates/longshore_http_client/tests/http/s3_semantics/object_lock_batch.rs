// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Batch delete and legacy compatibility tests for Object Lock on `Server`.

use super::object_lock::{LockWorld, CHECKSUM};
use super::origin::{request, with_body};

#[test]
fn disabled_batch_delete_and_legacy_queries_preserve_compatibility() {
    // Object Lock disabled: >16 keys in one DeleteObjects body are all erased.
    let mut disabled = LockWorld::new(110, 24);
    let mut xml = String::from("<Delete>");
    for idx in 0..20 {
        let key = format!("k{idx:02}");
        let put = disabled.exchange(&with_body("PUT", &format!("/{key}"), &[], b"v"));
        assert_eq!(put.status, "HTTP/1.1 200 OK");
        xml.push_str(&format!("<Object><Key>{key}</Key></Object>"));
    }
    xml.push_str("</Delete>");
    let del = disabled.exchange(&with_body("POST", "/?delete=", &[CHECKSUM], xml.as_bytes()));
    assert_eq!(del.status, "HTTP/1.1 200 OK");
    assert!(!del.text().contains("<Error>"), "{}", del.text());
    for idx in 0..20 {
        assert_eq!(
            disabled.server.object(&format!("/k{idx:02}")),
            None,
            "k{idx:02} should be deleted"
        );
    }

    // Object Lock disabled: <VersionId> in batch delete is ignored and the key is erased.
    let put_ver = disabled.exchange(&with_body("PUT", "/ver", &[], b"v"));
    assert_eq!(put_ver.status, "HTTP/1.1 200 OK");
    let del_ver = disabled.exchange(&with_body(
        "POST",
        "/?delete=",
        &[CHECKSUM],
        b"<Delete><Object><Key>ver</Key><VersionId>sim-v1</VersionId></Object></Delete>",
    ));
    assert_eq!(del_ver.status, "HTTP/1.1 200 OK");
    assert_eq!(disabled.server.object("/ver"), None);

    // Object Lock disabled: legacy non-lock query combinations are not rejected.
    let put_t = disabled.exchange(&with_body("PUT", "/t", &[], b"v"));
    assert_eq!(put_t.status, "HTTP/1.1 200 OK");
    let tagging_part = disabled.exchange(&request("GET", "/t?tagging&partNumber=1", &[]));
    assert_eq!(tagging_part.status, "HTTP/1.1 200 OK");

    // Object Lock disabled: >8 erase_denied refusals keep legacy 200 with 8 <Error> entries.
    disabled.server.deny_erase("deny/");
    let mut denied_xml = String::from("<Delete>");
    for idx in 0..10 {
        denied_xml.push_str(&format!("<Object><Key>deny/{idx:02}</Key></Object>"));
    }
    denied_xml.push_str("</Delete>");
    let del_denied = disabled.exchange(&with_body(
        "POST",
        "/?delete=",
        &[CHECKSUM],
        denied_xml.as_bytes(),
    ));
    assert_eq!(del_denied.status, "HTTP/1.1 200 OK");
    assert_eq!(del_denied.text().matches("<Error>").count(), 8);
}

#[test]
fn enabled_batch_delete_erases_over_16_versioned_entries() {
    let mut enabled = LockWorld::new(111, 24);
    enabled.server.enable_object_lock(None);
    let mut lock_xml = String::from("<Delete>");
    for idx in 0..20 {
        let key = format!("v{idx:02}");
        let put = enabled.exchange(&with_body("PUT", &format!("/{key}"), &[], b"v"));
        assert_eq!(put.status, "HTTP/1.1 200 OK");
        let vid = put.header("x-amz-version-id").unwrap();
        lock_xml.push_str(&format!(
            "<Object><Key>{key}</Key><VersionId>{vid}</VersionId></Object>"
        ));
    }
    lock_xml.push_str("</Delete>");
    let del_locked = enabled.exchange(&with_body(
        "POST",
        "/?delete=",
        &[CHECKSUM],
        lock_xml.as_bytes(),
    ));
    assert_eq!(del_locked.status, "HTTP/1.1 200 OK");
    assert!(
        !del_locked.text().contains("<Error>"),
        "{}",
        del_locked.text()
    );
    for idx in 0..20 {
        assert_eq!(
            enabled.server.object(&format!("/v{idx:02}")),
            None,
            "v{idx:02} should be deleted"
        );
    }
}

#[test]
fn batch_delete_refusal_overflow_returns_internal_error_instead_of_omitting_entries() {
    let mut w = LockWorld::new(112, 16);
    w.server.enable_object_lock(None);
    let mut lock_xml = String::from("<Delete>");
    for idx in 0..10 {
        let key = format!("c{idx:02}");
        let put = w.exchange(&with_body(
            "PUT",
            &format!("/{key}"),
            &[
                CHECKSUM,
                "x-amz-object-lock-mode: COMPLIANCE",
                "x-amz-object-lock-retain-until-date: 2026-01-01T00:05:00Z",
            ],
            b"worm",
        ));
        assert_eq!(put.status, "HTTP/1.1 200 OK");
        let vid = put.header("x-amz-version-id").unwrap();
        lock_xml.push_str(&format!(
            "<Object><Key>{key}</Key><VersionId>{vid}</VersionId></Object>"
        ));
    }
    lock_xml.push_str("</Delete>");

    let resp = w.exchange(&with_body(
        "POST",
        "/?delete=",
        &[CHECKSUM],
        lock_xml.as_bytes(),
    ));
    assert!(resp.status.starts_with("HTTP/1.1 500"), "{}", resp.status);
    assert!(resp.text().contains("<Code>InternalError</Code>"));
    for idx in 0..10 {
        assert_eq!(
            w.server.object(&format!("/c{idx:02}")),
            Some(&b"worm"[..]),
            "c{idx:02} must remain stored"
        );
    }
}
