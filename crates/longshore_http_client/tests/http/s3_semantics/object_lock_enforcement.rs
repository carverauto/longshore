// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! In-tree server Object Lock multi-version, enforcement, and query tests.

use super::object_lock::{LockWorld, BYPASS, CHECKSUM};
use super::origin::{error_document, no_such_key, request, with_body, Answer};
use longshore_http_client::server::{LockMode, LockPeriod};

#[test]
fn multiversion_storage_delete_markers_and_listing() {
    let mut w = LockWorld::new(103, 16);
    w.server
        .enable_object_lock(Some((LockMode::Governance, LockPeriod::Days(1))));
    let p1 = w.exchange(&with_body("PUT", "/k", &[], b"v1"));
    assert_eq!(p1.header("x-amz-version-id"), Some("sim-v1"));
    let p2 = w.exchange(&with_body("PUT", "/k", &[], b"v2"));
    assert_eq!(p2.header("x-amz-version-id"), Some("sim-v2"));
    assert_eq!(w.server.object("/k"), Some(&b"v2"[..]));
    assert_eq!(
        w.exchange(&request("GET", "/k?versionId=sim-v1", &[]))
            .text(),
        "v1"
    );

    let list1 = w.exchange(&request("GET", "/?list-type=2", &[]));
    assert_eq!(list1.text().matches("<Contents>").count(), 1);
    assert!(list1.text().contains("<Size>2</Size>"));

    let del1 = w.exchange(&request("DELETE", "/k", &[]));
    assert_eq!(del1.header("x-amz-delete-marker"), Some("true"));
    assert_eq!(del1.header("x-amz-version-id"), Some("sim-v3"));
    assert_eq!(w.server.object("/k"), None);
    let list2 = w.exchange(&request("GET", "/?list-type=2", &[]));
    assert_eq!(list2.text().matches("<Contents>").count(), 0);

    let del2 = w.exchange(&request("DELETE", "/k", &[]));
    assert_eq!(del2.header("x-amz-version-id"), Some("sim-v4"));

    let inm = w.exchange(&with_body("PUT", "/k", &["If-None-Match: *"], b"v5"));
    assert_eq!(inm.status, "HTTP/1.1 200 OK");
    let inm_fail = w.exchange(&with_body("PUT", "/k", &["If-None-Match: *"], b"v6"));
    assert_eq!(inm_fail.status, "HTTP/1.1 412 Precondition Failed");
}

#[test]
fn copy_and_multipart_with_object_lock() {
    let mut w = LockWorld::new(108, 16);
    w.server
        .enable_object_lock(Some((LockMode::Governance, LockPeriod::Days(1))));
    let _: Answer = w.exchange(&with_body(
        "PUT",
        "/src",
        &[
            CHECKSUM,
            "x-amz-object-lock-mode: COMPLIANCE",
            "x-amz-object-lock-retain-until-date: 2026-01-10T00:00:00Z",
            "x-amz-object-lock-legal-hold: ON",
        ],
        b"src",
    ));
    let copy = w.exchange(&with_body(
        "PUT",
        "/copy",
        &["x-amz-copy-source: /bucket/src"],
        b"",
    ));
    assert_eq!(copy.status, "HTTP/1.1 200 OK");
    let copy_head = w.exchange(&request("HEAD", "/copy", &[]));
    assert_eq!(
        copy_head.header("x-amz-object-lock-mode"),
        Some("GOVERNANCE")
    );
    assert_eq!(copy_head.header("x-amz-object-lock-legal-hold"), None);

    let begun = w.exchange(&request("POST", "/mp?uploads=", &[]));
    assert_eq!(begun.status, "HTTP/1.1 200 OK");
    let part = w.exchange(&with_body(
        "PUT",
        "/mp?partNumber=1&uploadId=sim-upload-1",
        &[CHECKSUM],
        b"part1",
    ));
    let tag = part.header("ETag").unwrap().trim_matches('"').to_owned();
    let complete_xml = format!(
        "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber>\
         <ETag>&quot;{tag}&quot;</ETag><ChecksumCRC64NVME>AAAAAAAAAAAA</ChecksumCRC64NVME>\
         </Part></CompleteMultipartUpload>"
    );
    let done = w.exchange(&with_body(
        "POST",
        "/mp?uploadId=sim-upload-1",
        &[CHECKSUM],
        complete_xml.as_bytes(),
    ));
    assert_eq!(done.status, "HTTP/1.1 200 OK");
    let mp_head = w.exchange(&request("HEAD", "/mp", &[]));
    assert_eq!(mp_head.header("x-amz-object-lock-mode"), Some("GOVERNANCE"));
}

#[test]
fn compliance_retention_and_delete_refusal() {
    let mut w = LockWorld::new(104, 16);
    w.server.enable_object_lock(None);

    let comp = w.exchange(&with_body(
        "PUT",
        "/c",
        &[
            CHECKSUM,
            "x-amz-object-lock-mode: COMPLIANCE",
            "x-amz-object-lock-retain-until-date: 2026-01-01T00:01:00Z",
        ],
        b"comp",
    ));
    assert_eq!(comp.header("x-amz-version-id"), Some("sim-v1"));

    for hdrs in [&[][..], &[BYPASS][..]] {
        let d = w.exchange(&request("DELETE", "/c?versionId=sim-v1", hdrs));
        assert_eq!(d.status, "HTTP/1.1 403 Forbidden");
    }
    for body in [
        &b"<Retention><Mode>COMPLIANCE</Mode><RetainUntilDate>2026-01-01T00:00:30Z</RetainUntilDate></Retention>"[..],
        b"<Retention><Mode>GOVERNANCE</Mode><RetainUntilDate>2026-01-01T00:02:00Z</RetainUntilDate></Retention>",
        b"<Retention/>",
    ] {
        let r = w.exchange(&with_body("PUT", "/c?retention", &[CHECKSUM, BYPASS], body));
        assert_eq!(r.status, "HTTP/1.1 403 Forbidden");
    }
    let extend = w.exchange(&with_body(
        "PUT",
        "/c?retention",
        &[CHECKSUM],
        b"<Retention><Mode><!-- x -->COMPLIANCE</Mode><RetainUntilDate><![CDATA[2026-01-01T00:02:00Z]]></RetainUntilDate></Retention>",
    ));
    assert_eq!(extend.status, "HTTP/1.1 200 OK");
    let get_ret = w.exchange(&request("GET", "/c?retention", &[]));
    assert_eq!(get_ret.header("Content-Type"), Some("application/xml"));
    assert!(get_ret.text().contains("2026-01-01T00:02:00Z"));
}

#[test]
fn compliance_batch_delete_and_virtual_clock_expiry() {
    let mut w = LockWorld::new(109, 16);
    w.server.enable_object_lock(None);
    let comp = w.exchange(&with_body(
        "PUT",
        "/c",
        &[
            CHECKSUM,
            "x-amz-object-lock-mode: COMPLIANCE",
            "x-amz-object-lock-retain-until-date: 2026-01-01T00:02:00Z",
        ],
        b"comp",
    ));
    assert_eq!(comp.header("x-amz-version-id"), Some("sim-v1"));

    // Batch delete accepts <VersionId> before <Key> and refuses locked versions.
    let batch = w.exchange(&with_body(
        "POST",
        "/?delete=",
        &[CHECKSUM, BYPASS],
        b"<Delete><Object><VersionId>sim-v1</VersionId><Key>c</Key></Object></Delete>",
    ));
    assert_eq!(batch.status, "HTTP/1.1 200 OK");
    assert!(batch
        .text()
        .contains("<VersionId>sim-v1</VersionId><Code>AccessDenied</Code>"));

    // Batch delete without VersionId percent-encodes missing keys and inserts a marker.
    let batch_marker = w.exchange(&with_body(
        "POST",
        "/?delete=",
        &[CHECKSUM],
        b"<Delete><Object><Key>c</Key></Object><Object><Key>never stored</Key></Object></Delete>",
    ));
    assert_eq!(batch_marker.status, "HTTP/1.1 200 OK");
    assert_eq!(w.server.object("/c"), None);
    assert_eq!(
        w.exchange(&request("GET", "/c?versionId=sim-v1", &[]))
            .text(),
        "comp"
    );

    w.io.advance_secs(120);
    assert_eq!(
        w.exchange(&request("DELETE", "/c?versionId=sim-v1", &[]))
            .status,
        "HTTP/1.1 204 No Content"
    );
}

#[test]
fn governance_bypass_and_legal_hold_enforcement() {
    let mut w = LockWorld::new(107, 16);
    w.server.enable_object_lock(None);

    let gov = w.exchange(&with_body(
        "PUT",
        "/g",
        &[
            CHECKSUM,
            "x-amz-object-lock-mode: GOVERNANCE",
            "x-amz-object-lock-retain-until-date: 2026-01-01T00:05:00Z",
            "x-amz-object-lock-legal-hold: ON",
        ],
        b"gov",
    ));
    assert_eq!(gov.header("x-amz-version-id"), Some("sim-v1"));
    assert_eq!(
        w.exchange(&request("DELETE", "/g?versionId=sim-v1", &[BYPASS]))
            .status,
        "HTTP/1.1 403 Forbidden"
    );
    let hold_off = w.exchange(&with_body(
        "PUT",
        "/g?legal-hold",
        &[CHECKSUM],
        b"<LegalHold><Status>OFF</Status></LegalHold>",
    ));
    assert_eq!(hold_off.status, "HTTP/1.1 200 OK");
    let get_hold = w.exchange(&request("GET", "/g?legal-hold", &[]));
    assert_eq!(get_hold.header("Content-Type"), Some("application/xml"));
    assert!(get_hold.text().contains("<Status>OFF</Status>"));

    assert_eq!(
        w.exchange(&request("DELETE", "/g?versionId=sim-v1", &[]))
            .status,
        "HTTP/1.1 403 Forbidden"
    );
    assert_eq!(
        w.exchange(&with_body(
            "PUT",
            "/g?retention",
            &[CHECKSUM],
            b"<Retention/>"
        ))
        .status,
        "HTTP/1.1 403 Forbidden"
    );
    assert_eq!(
        w.exchange(&with_body(
            "PUT",
            "/g?retention",
            &[CHECKSUM, BYPASS],
            b"<Retention/>"
        ))
        .status,
        "HTTP/1.1 200 OK"
    );
    assert_eq!(
        w.exchange(&request("DELETE", "/g?versionId=sim-v1", &[]))
            .status,
        "HTTP/1.1 204 No Content"
    );
}

#[test]
fn subresource_query_conflicts_and_error_semantics() {
    let mut w = LockWorld::new(105, 8);
    w.server.enable_object_lock(None);
    let _: Answer = w.exchange(&with_body("PUT", "/k", &[CHECKSUM], b"data"));
    let _: Answer = w.exchange(&request("DELETE", "/k", &[]));

    for q in [
        "/k?tagging&retention",
        "/k?tagging&legal-hold",
        "/k?retention&legal-hold",
        "/k?partNumber=1&retention",
    ] {
        let a = w.exchange(&request("GET", q, &[]));
        assert_eq!(a.status, "HTTP/1.1 400 Bad Request", "{q}");
        assert!(a.text().contains("<Code>InvalidRequest</Code>"));
    }

    let missing = w.exchange(&request("GET", "/missing?retention", &[]));
    assert_eq!(missing.status, "HTTP/1.1 404 Not Found");
    assert_eq!(missing.text(), no_such_key("missing"));

    let bad_ver = w.exchange(&request("GET", "/k?retention&versionId=sim-v99", &[]));
    assert_eq!(bad_ver.status, "HTTP/1.1 404 Not Found");
    assert!(bad_ver.text().contains("<Code>NoSuchVersion</Code>"));

    let on_marker = w.exchange(&request("GET", "/k?retention&versionId=sim-v2", &[]));
    assert_eq!(on_marker.status, "HTTP/1.1 405 Method Not Allowed");
    assert!(on_marker.text().contains("<Code>MethodNotAllowed</Code>"));

    for q in [
        "/k?retention&versionId=sim-v1",
        "/k?legal-hold&versionId=sim-v1",
    ] {
        let unset = w.exchange(&request("GET", q, &[]));
        assert_eq!(unset.status, "HTTP/1.1 404 Not Found");
        assert!(unset
            .text()
            .contains("ObjectLockConfigurationNotFoundError"));
    }

    let bad_xml = w.exchange(&with_body(
        "PUT",
        "/k?retention&versionId=sim-v1",
        &[CHECKSUM],
        b"<Retention><Mode>GOVERNANCE</Mode></Retention>",
    ));
    assert_eq!(bad_xml.status, "HTTP/1.1 400 Bad Request");
    assert!(bad_xml.text().contains("<Code>MalformedXML</Code>"));

    let past = w.exchange(&with_body(
        "PUT",
        "/k?retention&versionId=sim-v1",
        &[CHECKSUM],
        b"<Retention><Mode>GOVERNANCE</Mode><RetainUntilDate>2026-01-01T00:00:00Z</RetainUntilDate></Retention>",
    ));
    assert_eq!(past.status, "HTTP/1.1 400 Bad Request");
    assert_eq!(
        past.text(),
        error_document(
            "InvalidArgument",
            "The retain until date must be in the future!",
            ""
        )
    );
}

#[test]
fn batch_delete_handles_over_16_entries_and_preserves_disabled_legacy_behavior() {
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

    // Object Lock enabled: >16 versioned entries in one DeleteObjects body are all erased.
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
