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

/// Proleptic Gregorian `(year, month, day)` for a day count since `1970-01-01`.
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

fn put_digits(out: &mut [u8], at: usize, width: usize, mut v: u64) {
    for i in (0..width).rev() {
        out[at + i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
}

/// Format `unix_secs` as `YYYY-MM-DDTHH:MM:SSZ`.
pub(super) fn iso8601_utc(unix_secs: u64) -> [u8; 20] {
    let (year, month, day) = civil_from_days(unix_secs / 86_400);
    let secs = unix_secs % 86_400;
    let mut out = *b"0000-00-00T00:00:00Z";
    put_digits(&mut out, 0, 4, year.min(9999));
    put_digits(&mut out, 5, 2, month);
    put_digits(&mut out, 8, 2, day);
    put_digits(&mut out, 11, 2, secs / 3600);
    put_digits(&mut out, 14, 2, secs / 60 % 60);
    put_digits(&mut out, 17, 2, secs % 60);
    out
}

/// Parse `YYYY-MM-DD[T|t]HH:MM:SS[.f+](Z|z|+-HH:MM)` into UTC Unix seconds.
pub(super) fn parse_iso8601_utc(text: &[u8]) -> Option<u64> {
    if text.len() < 20
        || text[4] != b'-'
        || text[7] != b'-'
        || !matches!(text[10], b'T' | b't')
        || text[13] != b':'
        || text[16] != b':'
    {
        return None;
    }
    let (year, month, day) = (
        digits(&text[0..4])?,
        digits(&text[5..7])?,
        digits(&text[8..10])?,
    );
    let (hour, minute, second) = (
        digits(&text[11..13])?,
        digits(&text[14..16])?,
        digits(&text[17..19])?,
    );
    if !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut pos = 19;
    if text.get(pos) == Some(&b'.') {
        pos += 1;
        let frac = text[pos..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if !(1..=9).contains(&frac) {
            return None;
        }
        pos += frac;
    }
    let offset_secs = match *text.get(pos..)? {
        [b'Z' | b'z'] => 0i64,
        [sign @ (b'+' | b'-'), h0, h1, b':', m0, m1] => {
            let (oh, om) = (digits(&[h0, h1])?, digits(&[m0, m1])?);
            if oh > 23 || om > 59 {
                return None;
            }
            let mag = oh * 3600 + om * 60;
            if sign == b'+' {
                mag
            } else {
                -mag
            }
        }
        _ => return None,
    };
    const MAX_UTC_SECS: i64 = 253_402_300_799; // 9999-12-31T23:59:59Z
    let days = days_from_civil(year, month, day);
    let secs = days
        .checked_mul(86_400)?
        .checked_add(hour * 3600 + minute * 60 + second.min(59))?
        .checked_sub(offset_secs)?;
    if secs > MAX_UTC_SECS {
        return None;
    }
    u64::try_from(secs).ok()
}

/// Add `years` calendar years in UTC, clamping Feb 29 to Feb 28 in non-leap years.
pub(super) fn add_utc_years(unix_secs: u64, years: u32) -> Option<u64> {
    let (year, month, day) = civil_from_days(unix_secs / 86_400);
    let target_year = year.checked_add(u64::from(years))?;
    if target_year > 9999 {
        return None;
    }
    let target_year_i = i64::try_from(target_year).ok()?;
    let month_i = i64::try_from(month).ok()?;
    let max_day = u64::try_from(days_in_month(target_year_i, month_i)).ok()?;
    let clamped_day = i64::try_from(day.min(max_day)).ok()?;
    let days = days_from_civil(target_year_i, month_i, clamped_day);
    let days_u = u64::try_from(days).ok()?;
    days_u.checked_mul(86_400)?.checked_add(unix_secs % 86_400)
}
