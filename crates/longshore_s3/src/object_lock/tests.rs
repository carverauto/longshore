// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

use super::*;

#[test]
fn mode_and_legal_hold_parse_exact_values() {
    assert_eq!(
        ObjectLockMode::parse(b"GOVERNANCE"),
        Some(ObjectLockMode::Governance)
    );
    assert_eq!(
        ObjectLockMode::parse(b"COMPLIANCE"),
        Some(ObjectLockMode::Compliance)
    );
    for bad in [b"governance".as_slice(), b"COMPLIANCE ", b"", b"NONE"] {
        assert_eq!(ObjectLockMode::parse(bad), None);
    }

    assert_eq!(LegalHold::parse(b"ON"), Some(LegalHold::On));
    assert_eq!(LegalHold::parse(b"OFF"), Some(LegalHold::Off));
    for bad in [b"on".as_slice(), b"TRUE", b"", b"OFF "] {
        assert_eq!(LegalHold::parse(bad), None);
    }
}

#[test]
fn default_retention_rejects_zero_duration() {
    assert!(
        DefaultRetention::new(ObjectLockMode::Governance, DefaultRetentionPeriod::Days(0))
            .is_none()
    );
    assert!(
        DefaultRetention::new(ObjectLockMode::Compliance, DefaultRetentionPeriod::Years(0))
            .is_none()
    );
    let rule = DefaultRetention::new(ObjectLockMode::Compliance, DefaultRetentionPeriod::Years(3))
        .unwrap();
    assert_eq!(rule.mode(), ObjectLockMode::Compliance);
    assert_eq!(rule.period(), DefaultRetentionPeriod::Years(3));
}

#[test]
fn configuration_writes_and_parses_with_and_without_rule() {
    let mut buf = [0u8; 512];
    for cfg in [
        ObjectLockConfiguration::enabled(None),
        ObjectLockConfiguration::enabled(DefaultRetention::new(
            ObjectLockMode::Governance,
            DefaultRetentionPeriod::Days(30),
        )),
        ObjectLockConfiguration::enabled(DefaultRetention::new(
            ObjectLockMode::Compliance,
            DefaultRetentionPeriod::Years(7),
        )),
    ] {
        let n = write_object_lock_configuration(&mut buf, &cfg).unwrap();
        let xml = core::str::from_utf8(&buf[..n]).unwrap();
        assert!(xml.contains("xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\""));
        assert_eq!(ObjectLockConfiguration::parse(&buf[..n]), Ok(cfg));
        assert_eq!(
            write_object_lock_configuration(&mut buf[..n - 1], &cfg),
            None
        );
    }
}

#[test]
fn retention_writes_and_parses_some_and_none() {
    let mut buf = [0u8; 256];
    let n_empty = write_retention(&mut buf, None).unwrap();
    assert_eq!(
        core::str::from_utf8(&buf[..n_empty]).unwrap(),
        "<Retention xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"/>"
    );
    assert_eq!(Retention::parse(&buf[..n_empty]), Ok(None));
    assert_eq!(
        Retention::parse(b"<?xml version=\"1.0\"?><Retention>\n  <!-- empty -->\n</Retention>"),
        Ok(None)
    );
    assert_eq!(write_retention(&mut buf[..n_empty - 1], None), None);

    let r = Retention::new(ObjectLockMode::Governance, 1_794_441_600).unwrap();
    let n = write_retention(&mut buf, Some(&r)).unwrap();
    assert!(core::str::from_utf8(&buf[..n])
        .unwrap()
        .contains("xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\""));
    assert_eq!(Retention::parse(&buf[..n]), Ok(Some(r)));
    assert_eq!(write_retention(&mut buf[..n - 1], Some(&r)), None);
}

#[test]
fn legal_hold_writes_and_parses() {
    let mut buf = [0u8; 256];
    for hold in [LegalHold::On, LegalHold::Off] {
        let n = write_legal_hold(&mut buf, hold).unwrap();
        assert!(core::str::from_utf8(&buf[..n])
            .unwrap()
            .contains("xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\""));
        assert_eq!(LegalHold::parse_xml(&buf[..n]), Ok(hold));
        assert_eq!(write_legal_hold(&mut buf[..n - 1], hold), None);
    }
}

#[test]
fn comments_pis_and_nested_elements_cannot_spoof_fields() {
    let doc = b"\xEF\xBB\xBF<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
        <!-- <Mode>COMPLIANCE</Mode> -->\
        <?pi <Days>999</Days>?>\
        <ObjectLockConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
            <Extra><Rule><DefaultRetention><Mode>COMPLIANCE</Mode><Years>5</Years></DefaultRetention></Rule></Extra>\
            <ObjectLockEnabled>Enabled</ObjectLockEnabled>\
            <Rule>\
                <!-- <Years>99</Years> -->\
                <DefaultRetention>\
                    <Days>14</Days>\
                    <Mode>GOVERNANCE</Mode>\
                </DefaultRetention>\
            </Rule>\
        </ObjectLockConfiguration>";
    let cfg = ObjectLockConfiguration::parse(doc).unwrap();
    assert_eq!(
        cfg,
        ObjectLockConfiguration::enabled(DefaultRetention::new(
            ObjectLockMode::Governance,
            DefaultRetentionPeriod::Days(14)
        ))
    );

    let spoofed_retention = b"<Retention><Other><Mode>COMPLIANCE</Mode></Other>\
        <!-- <RetainUntilDate>2030-01-01T00:00:00Z</RetainUntilDate> --></Retention>";
    assert_eq!(Retention::parse(spoofed_retention), Ok(None));
}

#[test]
fn rejects_wrong_roots_and_malformed_documents() {
    assert_eq!(
        ObjectLockConfiguration::parse(b"<Error><Code>AccessDenied</Code></Error>"),
        Err(ObjectLockError::NotAnObjectLockDocument)
    );
    assert_eq!(
        Retention::parse(b"<LegalHold><Status>ON</Status></LegalHold>"),
        Err(ObjectLockError::NotAnObjectLockDocument)
    );
    assert_eq!(
        LegalHold::parse_xml(b"<Retention/>"),
        Err(ObjectLockError::NotAnObjectLockDocument)
    );

    for bad_cfg in [
        b"<ObjectLockConfiguration/>".as_slice(),
        b"<ObjectLockConfiguration><ObjectLockEnabled>Disabled</ObjectLockEnabled></ObjectLockConfiguration>",
        b"<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled><ObjectLockEnabled>Enabled</ObjectLockEnabled></ObjectLockConfiguration>",
        b"<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled><Rule/></ObjectLockConfiguration>",
        b"<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled><Rule><DefaultRetention><Mode>GOVERNANCE</Mode><Days>0</Days></DefaultRetention></Rule></ObjectLockConfiguration>",
        b"<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled><Rule><DefaultRetention><Mode>GOVERNANCE</Mode><Days>1</Days><Years>1</Years></DefaultRetention></Rule></ObjectLockConfiguration>",
        b"<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled><Rule><DefaultRetention><Mode>GOVERNANCE</Mode><Days>1</Days></DefaultRetention></Rule><Rule/></ObjectLockConfiguration>",
        b"<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled><Rule>junk<DefaultRetention><Mode>GOVERNANCE</Mode><Days>1</Days></DefaultRetention></Rule></ObjectLockConfiguration>",
        b"<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled><Rule><DefaultRetention><Mode>GOVERNANCE</Mode>junk<Days>1</Days></DefaultRetention></Rule></ObjectLockConfiguration>",
        b"<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled><Rule><DefaultRetention><Mode>GOVERNANCE</Mode><Days>1</Days></DefaultRetention>junk</Rule></ObjectLockConfiguration>",
    ] {
        assert_eq!(
            ObjectLockConfiguration::parse(bad_cfg),
            Err(ObjectLockError::Malformed),
            "{}",
            String::from_utf8_lossy(bad_cfg)
        );
    }

    for bad_ret in [
        b"<Retention><Mode>COMPLIANCE</Mode></Retention>".as_slice(),
        b"<Retention><RetainUntilDate>2026-11-12T00:00:00Z</RetainUntilDate></Retention>",
        b"<Retention><Mode>COMPLIANCE</Mode><Mode>COMPLIANCE</Mode><RetainUntilDate>2026-11-12T00:00:00Z</RetainUntilDate></Retention>",
        b"<Retention><Mode>COMPLIANCE</Mode><RetainUntilDate>not-a-date</RetainUntilDate></Retention>",
        b"<Retention><Mode><x/>COMPLIANCE</Mode><RetainUntilDate>2026-11-12T00:00:00Z</RetainUntilDate></Retention>",
        b"<Retention>garbage</Retention>",
        b"<Retention>",
    ] {
        assert_eq!(
            Retention::parse(bad_ret),
            Err(ObjectLockError::Malformed),
            "{}",
            String::from_utf8_lossy(bad_ret)
        );
    }

    for bad_hold in [
        b"<LegalHold/>".as_slice(),
        b"<LegalHold><Status>YES</Status></LegalHold>",
        b"<LegalHold><Status>ON</Status><Status>OFF</Status></LegalHold>",
    ] {
        assert_eq!(
            LegalHold::parse_xml(bad_hold),
            Err(ObjectLockError::Malformed),
            "{}",
            String::from_utf8_lossy(bad_hold)
        );
    }
}

/// Text inside an element the parser does not know is passed over, so a
/// field S3 adds later does not make a document malformed; text inside the
/// known containers (`Rule`, `DefaultRetention`) is refused.
#[test]
fn text_in_unknown_elements_is_passed_over() {
    let doc = b"<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled>\
        <FutureField>some value</FutureField>\
        <Rule><DefaultRetention><Mode>GOVERNANCE</Mode><Days>3</Days>\
        <FutureLimit>9</FutureLimit></DefaultRetention></Rule></ObjectLockConfiguration>";
    assert_eq!(
        ObjectLockConfiguration::parse(doc),
        Ok(ObjectLockConfiguration::enabled(DefaultRetention::new(
            ObjectLockMode::Governance,
            DefaultRetentionPeriod::Days(3)
        )))
    );
}

/// `9999-12-31T23:59:59Z` is the latest instant S3's date format can say;
/// a retain-until date past it is refused rather than sent as another date.
#[test]
fn retention_past_year_9999_is_refused() {
    let last = 253_402_300_799; // 9999-12-31T23:59:59Z
    let r = Retention::new(ObjectLockMode::Compliance, last).unwrap();
    let mut buf = [0u8; 256];
    let n = write_retention(&mut buf, Some(&r)).unwrap();
    assert!(core::str::from_utf8(&buf[..n])
        .unwrap()
        .contains("<RetainUntilDate>9999-12-31T23:59:59Z</RetainUntilDate>"));
    assert_eq!(Retention::new(ObjectLockMode::Compliance, last + 1), None);
}

/// A retain-until date S3 stored with milliseconds reads back as the next
/// whole second, so sending it again never shortens the retention (which
/// S3 refuses on a COMPLIANCE object).
#[test]
fn fractional_retain_until_rounds_up() {
    let doc = |date: &str| {
        format!("<Retention><Mode>COMPLIANCE</Mode><RetainUntilDate>{date}</RetainUntilDate></Retention>")
    };
    let at = |date: &str| {
        Retention::parse(doc(date).as_bytes())
            .unwrap()
            .unwrap()
            .retain_until_secs()
    };
    // 2026-11-12T12:00:00Z is 1_794_484_800.
    assert_eq!(at("2026-11-12T12:00:00Z"), 1_794_484_800);
    assert_eq!(at("2026-11-12T12:00:00.000Z"), 1_794_484_800);
    assert_eq!(at("2026-11-12T12:00:00.500Z"), 1_794_484_801);
    assert_eq!(at("2026-11-12T12:00:00.001Z"), 1_794_484_801);
    assert_eq!(at("9999-12-31T23:59:59.5Z"), 253_402_300_799);
}
