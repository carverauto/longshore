// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Property tests (Hegel) for S3 Object Lock ISO-8601 timestamps and XML codecs.

use hegel::generators as gs;
use hegel::TestCase;
use longshore_s3::object_lock::{
    write_legal_hold, write_object_lock_configuration, write_retention, DefaultRetention,
    DefaultRetentionPeriod, LegalHold, ObjectLockConfiguration, ObjectLockError, ObjectLockMode,
    Retention,
};
use longshore_s3::time::{add_utc_years, iso8601_utc, parse_iso8601_utc};

/// The last second of the year 9999, the last a four-digit year can show.
const TIME_MAX: u64 = 253_402_300_799;

fn leap(year: u64) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

fn month_days(year: u64, month: u64) -> u64 {
    match month {
        2 if leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn calendar(unix_secs: u64) -> (u64, u64, u64) {
    let mut days = unix_secs / 86_400;
    let (mut year, mut month) = (1970, 1);
    while days >= 365 + u64::from(leap(year)) {
        days -= 365 + u64::from(leap(year));
        year += 1;
    }
    while days >= month_days(year, month) {
        days -= month_days(year, month);
        month += 1;
    }
    (year, month, days + 1)
}

fn draw_mode(tc: &TestCase) -> ObjectLockMode {
    if tc.draw(gs::booleans()) {
        ObjectLockMode::Governance
    } else {
        ObjectLockMode::Compliance
    }
}

fn draw_hold(tc: &TestCase) -> LegalHold {
    if tc.draw(gs::booleans()) {
        LegalHold::On
    } else {
        LegalHold::Off
    }
}

/// `iso8601_utc` agrees with a hand-counted calendar and round-trips through
/// `parse_iso8601_utc`, fractional seconds rounding up, while rejecting lowercase
/// separators and numeric UTC offsets.
#[hegel::test]
fn iso8601_agrees_with_calendar_and_round_trips(tc: TestCase) {
    let t = tc.draw(gs::integers::<u64>().min_value(0).max_value(TIME_MAX));
    let (year, month, day) = calendar(t);
    let (h, m, s) = (t % 86_400 / 3600, t % 3600 / 60, t % 60);
    let formatted = iso8601_utc(t);
    assert_eq!(
        core::str::from_utf8(&formatted).unwrap(),
        format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}Z")
    );
    assert_eq!(parse_iso8601_utc(&formatted), Some(t));

    // Fractional seconds (1..=9 digits) round-trip with uppercase T and Z.
    let frac_len = tc.draw(gs::integers::<usize>().min_value(0).max_value(9));
    let frac = if frac_len > 0 {
        let digits: String = (0..frac_len)
            .map(|_| char::from(b'0' + tc.draw(gs::integers::<u8>().min_value(0).max_value(9))))
            .collect();
        format!(".{digits}")
    } else {
        String::new()
    };
    let with_frac = format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}{frac}Z");
    // A non-zero fraction rounds up to the next second (never past
    // 9999-12-31T23:59:59Z), so a date read back never shortens a retention.
    let part = frac.bytes().any(|d| d.is_ascii_digit() && d != b'0');
    let expected = (t + u64::from(part)).min(253_402_300_799);
    assert_eq!(parse_iso8601_utc(with_frac.as_bytes()), Some(expected));

    // Lowercase t/z and +/-HH:MM offsets are rejected.
    let lower_t = format!("{year:04}-{month:02}-{day:02}t{h:02}:{m:02}:{s:02}{frac}Z");
    let lower_z = format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}{frac}z");
    assert_eq!(parse_iso8601_utc(lower_t.as_bytes()), None);
    assert_eq!(parse_iso8601_utc(lower_z.as_bytes()), None);

    let off_h = tc.draw(gs::integers::<u64>().min_value(0).max_value(23));
    let off_m = tc.draw(gs::integers::<u64>().min_value(0).max_value(59));
    let sign = if tc.draw(gs::booleans()) { '+' } else { '-' };
    let offset_str = format!(
        "{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}{frac}{sign}{off_h:02}:{off_m:02}"
    );
    assert_eq!(parse_iso8601_utc(offset_str.as_bytes()), None);
}

/// Only valid calendar dates parse, and single-byte mutations never panic.
#[hegel::test]
fn iso8601_rejects_invalid_dates_and_handles_mutations(tc: TestCase) {
    let t = tc.draw(gs::integers::<u64>().min_value(0).max_value(TIME_MAX));
    let (year, month, _) = calendar(t);
    let mut text = iso8601_utc(t);
    let day = tc.draw(gs::integers::<u64>().min_value(0).max_value(99));
    text[8] = b'0' + (day / 10) as u8;
    text[9] = b'0' + (day % 10) as u8;
    let real = (1..=month_days(year, month)).contains(&day);
    let parsed = parse_iso8601_utc(&text);
    assert_eq!(parsed.is_some(), real);
    if let Some(back) = parsed {
        assert_eq!(calendar(back), (year, month, day));
        assert_eq!(back % 86_400, t % 86_400);
    }

    let mut damaged = iso8601_utc(t);
    let at = tc.draw(gs::integers::<usize>().min_value(0).max_value(19));
    damaged[at] = tc.draw(gs::integers::<u8>());
    if let Some(back) = parse_iso8601_utc(&damaged) {
        let re = iso8601_utc(back);
        assert_eq!(re[..10], damaged[..10]);
        assert_eq!(re[11..19], damaged[11..19]);
    }
}

/// `add_utc_years` adds calendar years, clamps Feb 29 to Feb 28 in non-leap
/// years, preserves time of day, and returns `None` past year 9999.
#[hegel::test]
fn add_utc_years_agrees_with_calendar(tc: TestCase) {
    let t = tc.draw(gs::integers::<u64>().min_value(0).max_value(TIME_MAX));
    let years = tc.draw(gs::integers::<u32>().min_value(0).max_value(9000));
    let (year, month, day) = calendar(t);
    let target_year = year + u64::from(years);
    let res = add_utc_years(t, years);
    if target_year > 9999 {
        assert_eq!(res, None);
    } else {
        let out = res.unwrap();
        let expected_day = if month == 2 && day == 29 && !leap(target_year) {
            28
        } else {
            day
        };
        assert_eq!(calendar(out), (target_year, month, expected_day));
        assert_eq!(out % 86_400, t % 86_400);
    }
}

fn wrap_xml(tc: &TestCase, body: &str) -> String {
    let mut out = String::new();
    if tc.draw(gs::booleans()) {
        out += "<?xml version=\"1.0\" encoding=\"UTF-8\"?>";
    }
    if tc.draw(gs::booleans()) {
        out += "<!-- <Mode>COMPLIANCE</Mode><Status>ON</Status> -->\n";
    }
    out += body;
    if tc.draw(gs::booleans()) {
        out += "\n<?pi ignored?>";
    }
    out
}

/// Object Lock configuration round-trips with optional XML wrappers and rejects truncations.
#[hegel::test]
fn configuration_xml_round_trips_and_rejects_truncation(tc: TestCase) {
    let mut buf = [0u8; 512];
    let rule = if tc.draw(gs::booleans()) {
        let mode = draw_mode(&tc);
        let period = if tc.draw(gs::booleans()) {
            DefaultRetentionPeriod::Days(
                tc.draw(gs::integers::<u32>().min_value(1).max_value(36_500)),
            )
        } else {
            DefaultRetentionPeriod::Years(
                tc.draw(gs::integers::<u32>().min_value(1).max_value(100)),
            )
        };
        DefaultRetention::new(mode, period)
    } else {
        None
    };
    let cfg = ObjectLockConfiguration::enabled(rule);
    let n = write_object_lock_configuration(&mut buf, &cfg).unwrap();
    assert_eq!(
        write_object_lock_configuration(&mut buf[..n - 1], &cfg),
        None
    );
    let wrapped = wrap_xml(&tc, core::str::from_utf8(&buf[..n]).unwrap());
    assert_eq!(ObjectLockConfiguration::parse(wrapped.as_bytes()), Ok(cfg));
    let cut = tc.draw(gs::integers::<usize>().min_value(0).max_value(n - 1));
    assert_eq!(
        ObjectLockConfiguration::parse(&buf[..cut]),
        Err(ObjectLockError::Malformed)
    );
}

/// Retention XML (`Some` or `None`) round-trips and rejects truncations.
#[hegel::test]
fn retention_xml_round_trips_and_rejects_truncation(tc: TestCase) {
    let mut buf = [0u8; 512];
    let retention = if tc.draw(gs::booleans()) {
        Retention::new(
            draw_mode(&tc),
            tc.draw(gs::integers::<u64>().min_value(0).max_value(TIME_MAX)),
        )
    } else {
        None
    };
    let n = write_retention(&mut buf, retention.as_ref()).unwrap();
    assert_eq!(write_retention(&mut buf[..n - 1], retention.as_ref()), None);
    let wrapped = wrap_xml(&tc, core::str::from_utf8(&buf[..n]).unwrap());
    assert_eq!(Retention::parse(wrapped.as_bytes()), Ok(retention));
    let cut = tc.draw(gs::integers::<usize>().min_value(0).max_value(n - 1));
    assert_eq!(
        Retention::parse(&buf[..cut]),
        Err(ObjectLockError::Malformed)
    );
}

/// Legal hold XML round-trips and rejects truncations and single-byte mutations.
#[hegel::test]
fn legal_hold_xml_round_trips_and_rejects_truncation(tc: TestCase) {
    let mut buf = [0u8; 256];
    let hold = draw_hold(&tc);
    let n = write_legal_hold(&mut buf, hold).unwrap();
    assert_eq!(write_legal_hold(&mut buf[..n - 1], hold), None);
    let wrapped = wrap_xml(&tc, core::str::from_utf8(&buf[..n]).unwrap());
    assert_eq!(LegalHold::parse_xml(wrapped.as_bytes()), Ok(hold));
    let cut = tc.draw(gs::integers::<usize>().min_value(0).max_value(n - 1));
    assert_eq!(
        LegalHold::parse_xml(&buf[..cut]),
        Err(ObjectLockError::Malformed)
    );
    let at = tc.draw(gs::integers::<usize>().min_value(0).max_value(n - 1));
    buf[at] = tc.draw(gs::integers::<u8>());
    assert!(matches!(
        LegalHold::parse_xml(&buf[..n]),
        Ok(_) | Err(ObjectLockError::Malformed | ObjectLockError::NotAnObjectLockDocument)
    ));
}

/// Arbitrary bytes and single-byte mutations never panic any Object Lock parser.
#[hegel::test]
fn arbitrary_bytes_are_safe_for_object_lock_parsers(tc: TestCase) {
    const STARTS: [&[u8]; 4] = [
        b"",
        b"<ObjectLockConfiguration><ObjectLockEnabled>",
        b"<Retention><Mode>",
        b"<LegalHold><Status>",
    ];
    let start = STARTS[tc.draw(
        gs::integers::<usize>()
            .min_value(0)
            .max_value(STARTS.len() - 1),
    )];
    let data = [start, &tc.draw(gs::binary().max_size(300))].concat();
    assert!(matches!(
        ObjectLockConfiguration::parse(&data),
        Ok(_) | Err(ObjectLockError::Malformed | ObjectLockError::NotAnObjectLockDocument)
    ));
    assert!(matches!(
        Retention::parse(&data),
        Ok(_) | Err(ObjectLockError::Malformed | ObjectLockError::NotAnObjectLockDocument)
    ));
    assert!(matches!(
        LegalHold::parse_xml(&data),
        Ok(_) | Err(ObjectLockError::Malformed | ObjectLockError::NotAnObjectLockDocument)
    ));
    let _: Option<ObjectLockMode> = ObjectLockMode::parse(&data);
    let _: Option<LegalHold> = LegalHold::parse(&data);
    let _: Option<u64> = parse_iso8601_utc(&data);
}
