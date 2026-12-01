// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! HTTP dates in the one form a server sends, the IMF-fixdate of RFC 9110
//! §5.6.7: `Sun, 06 Nov 1994 08:49:37 GMT`. Read without allocating.

const DAYS: [&[u8]; 7] = [b"Mon", b"Tue", b"Wed", b"Thu", b"Fri", b"Sat", b"Sun"];
const MONTHS: [&[u8]; 12] = [
    b"Jan", b"Feb", b"Mar", b"Apr", b"May", b"Jun", b"Jul", b"Aug", b"Sep", b"Oct", b"Nov", b"Dec",
];

/// Seconds since 1970-01-01 00:00:00 UTC of an IMF-fixdate, or `None` if
/// `v` is not one.
pub(super) fn imf_fixdate(v: &[u8]) -> Option<i64> {
    let v: &[u8; 29] = v.try_into().ok()?;
    let punctuation = [(3, b','), (4, b' '), (7, b' '), (11, b' '), (16, b' ')];
    if !DAYS.contains(&&v[..3])
        || punctuation.iter().any(|(at, b)| v[*at] != *b)
        || &v[19..20] != b":"
        || &v[22..23] != b":"
        || &v[25..] != b" GMT"
    {
        return None;
    }
    let month = (1..).zip(MONTHS).find(|(_, m)| *m == &v[8..11])?.0;
    let (day, year) = (digits(&v[5..7])?, digits(&v[12..16])?);
    let (hour, minute, second) = (
        digits(&v[17..19])?,
        digits(&v[20..22])?,
        digits(&v[23..25])?,
    );
    if day == 0 || day > days_in_month(year, month) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
}

/// The decimal number `v` spells, every byte a digit.
fn digits(v: &[u8]) -> Option<i64> {
    v.iter().try_fold(0i64, |n, b| {
        b.is_ascii_digit().then(|| n * 10 + i64::from(b - b'0'))
    })
}

fn days_in_month(year: i64, month: i64) -> i64 {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 to this date of the proleptic Gregorian calendar
/// (Howard Hinnant's `days_from_civil`).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
