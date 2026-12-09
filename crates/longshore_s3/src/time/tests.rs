// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

use super::{
    add_utc_years, amz_date, http_date, iso8601_utc, parse_amz_date, parse_http_date,
    parse_iso8601_utc,
};

fn s(t: u64) -> String {
    String::from_utf8(amz_date(t).to_vec()).unwrap()
}

#[test]
fn formats_known_instants() {
    assert_eq!(s(0), "19700101T000000Z");
    assert_eq!(
        s(1_440_938_160),
        "20150830T123600Z",
        "the SigV4 test-suite timestamp"
    );
    assert_eq!(
        s(951_782_400),
        "20000229T000000Z",
        "leap day in a century leap year"
    );
    assert_eq!(s(951_868_799), "20000229T235959Z");
    assert_eq!(
        s(4_107_542_399),
        "21000228T235959Z",
        "2100 is not a leap year"
    );
    assert_eq!(s(4_107_542_400), "21000301T000000Z");
    assert_eq!(s(1_794_441_600), "20261112T000000Z");
}

/// Expected values from Python's `email.utils.formatdate`.
#[test]
fn formats_http_dates() {
    let d = |t: u64| String::from_utf8(http_date(t).to_vec()).unwrap();
    assert_eq!(d(0), "Thu, 01 Jan 1970 00:00:00 GMT");
    assert_eq!(d(1_435_361_952), "Fri, 26 Jun 2015 23:39:12 GMT");
    assert_eq!(d(951_782_400), "Tue, 29 Feb 2000 00:00:00 GMT");
    assert_eq!(d(4_107_542_399), "Sun, 28 Feb 2100 23:59:59 GMT");
    assert_eq!(d(1_794_441_600), "Thu, 12 Nov 2026 00:00:00 GMT");
}

#[test]
fn parses_the_dates_it_writes_and_nothing_else() {
    for t in [0, 1_435_361_952, 951_782_400, 4_107_542_399, 1_794_441_600] {
        assert_eq!(parse_http_date(&http_date(t)), Some(t));
    }
    assert_eq!(
        parse_http_date(b"Wed, 21 Oct 2015 07:28:00 GMT"),
        Some(1_445_412_480)
    );
    for bad in [
        &b""[..],
        b"Wed, 21 Oct 2015 07:28:00 UTC",
        b"Wed, 21 Oct 2015 07:28:00",
        b"Wed, 31 Feb 2015 07:28:00 GMT",
        b"Wed, 00 Oct 2015 07:28:00 GMT",
        b"Wed, 21 Okt 2015 07:28:00 GMT",
        b"Wed, 21 Oct 2015 24:28:00 GMT",
        b"Wed, 21 Oct 2015 07:60:00 GMT",
        b"Wed, 21 Oct 1969 07:28:00 GMT",
        b"Wed, 2x Oct 2015 07:28:00 GMT",
        b"Wednesday, 21-Oct-15 07:28:00 GMT",
    ] {
        assert_eq!(
            parse_http_date(bad),
            None,
            "{}",
            String::from_utf8_lossy(bad)
        );
    }
}

#[test]
fn parses_the_amz_dates_it_writes_and_nothing_else() {
    for t in [0, 1_369_353_600, 1_440_938_160, 951_782_400, 4_107_542_399] {
        assert_eq!(parse_amz_date(&amz_date(t)), Some(t));
    }
    assert_eq!(parse_amz_date(b"20130524T000000Z"), Some(1_369_353_600));
    for bad in [
        &b""[..],
        b"20130524T000000",
        b"20130524 000000Z",
        b"2013-05-24T00:00:00Z",
        b"20130231T000000Z",
        b"20131324T000000Z",
        b"20130024T000000Z",
        b"20130500T000000Z",
        b"20130524T240000Z",
        b"20130524T006000Z",
        b"19691231T235959Z",
        b"2013052xT000000Z",
        b"20130524T000000Zx",
    ] {
        assert_eq!(
            parse_amz_date(bad),
            None,
            "{}",
            String::from_utf8_lossy(bad)
        );
    }
}

#[test]
fn formats_and_parses_iso8601_utc() {
    let fmt = |t: u64| String::from_utf8(iso8601_utc(t).to_vec()).unwrap();
    assert_eq!(fmt(0), "1970-01-01T00:00:00Z");
    assert_eq!(fmt(951_782_400), "2000-02-29T00:00:00Z");
    assert_eq!(fmt(1_794_441_600), "2026-11-12T00:00:00Z");
    assert_eq!(fmt(4_107_542_399), "2100-02-28T23:59:59Z");

    for t in [
        0,
        951_782_400,
        1_794_441_600,
        4_107_542_399,
        253_402_300_799,
    ] {
        assert_eq!(parse_iso8601_utc(&iso8601_utc(t)), Some(t));
    }
    // Lowercase t/z, fractional seconds (1..=9 digits), timezone offsets, leap second.
    assert_eq!(
        parse_iso8601_utc(b"2026-11-12t00:00:00.123456789z"),
        Some(1_794_441_600)
    );
    assert_eq!(
        parse_iso8601_utc(b"2026-11-12T02:30:00+02:30"),
        Some(1_794_441_600)
    );
    assert_eq!(
        parse_iso8601_utc(b"2026-11-11T19:00:00-05:00"),
        Some(1_794_441_600)
    );
    assert_eq!(
        parse_iso8601_utc(b"2026-11-12T00:00:60Z"),
        Some(1_794_441_659)
    );
    // Clamping past year 9999 and rejecting UTC offsets crossing year 9999.
    assert_eq!(&iso8601_utc(253_402_300_799), b"9999-12-31T23:59:59Z");
    assert_eq!(&iso8601_utc(253_402_304_399), b"9999-12-31T23:59:59Z");
    assert_eq!(&iso8601_utc(u64::MAX), b"9999-12-31T23:59:59Z");
    assert_eq!(
        parse_iso8601_utc(b"9999-12-31T22:59:59-01:00"),
        Some(253_402_300_799)
    );
    assert_eq!(parse_iso8601_utc(b"9999-12-31T23:59:59-01:00"), None);
    for bad in [
        &b""[..],
        b"2026-11-12T00:00:00",
        b"2026-11-12 00:00:00Z",
        b"2026-11-12T00:00:00.Z",
        b"2026-11-12T00:00:00.1234567890Z",
        b"2026-02-29T00:00:00Z",
        b"2100-02-29T00:00:00Z",
        b"1970-01-01T00:30:00+01:00",
        b"1969-12-31T23:59:59Z",
        b"2026-11-12T00:00:00+24:00",
        b"2026-11-12T00:00:00+00:60",
        b"2026-11-12T00:00:00Zx",
    ] {
        assert_eq!(
            parse_iso8601_utc(bad),
            None,
            "{}",
            String::from_utf8_lossy(bad)
        );
    }
}

#[test]
fn adds_utc_years_with_leap_day_clamping() {
    // 2000-02-29 + 1 year -> 2001-02-28
    let leap_2000 = parse_iso8601_utc(b"2000-02-29T12:34:56Z").unwrap();
    let plus_1 = add_utc_years(leap_2000, 1).unwrap();
    assert_eq!(&iso8601_utc(plus_1), b"2001-02-28T12:34:56Z");
    // 2000-02-29 + 4 years -> 2004-02-29
    let plus_4 = add_utc_years(leap_2000, 4).unwrap();
    assert_eq!(&iso8601_utc(plus_4), b"2004-02-29T12:34:56Z");
    // 2000-02-29 + 100 years -> 2100-02-28 (2100 is not leap)
    let plus_100 = add_utc_years(leap_2000, 100).unwrap();
    assert_eq!(&iso8601_utc(plus_100), b"2100-02-28T12:34:56Z");
    // Overflow past 9999 returns None
    assert_eq!(add_utc_years(leap_2000, 8000), None);
    assert_eq!(add_utc_years(leap_2000, u32::MAX), None);
}
