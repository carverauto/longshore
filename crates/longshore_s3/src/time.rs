// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! UTC timestamps without a calendar library.

/// Year, month, day and day of the week (0 = Sunday) for a day count since 1970-01-01.
fn civil(days: u64) -> (u64, u64, u64, usize) {
    // Civil-from-days (Howard Hinnant's algorithm). From 1970 on, every term is
    // non-negative, so it runs in unsigned arithmetic.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    // 1970-01-01 was a Thursday.
    (year, month, day, ((days + 4) % 7) as usize)
}

fn put(out: &mut [u8], at: usize, width: usize, mut v: u64) {
    for i in (0..width).rev() {
        out[at + i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
}

/// `YYYYMMDDTHHMMSSZ` for a Unix time in seconds, as SigV4 wants it.
pub fn amz_date(unix_secs: u64) -> [u8; 16] {
    let (year, month, day, _) = civil(unix_secs / 86_400);
    let secs = unix_secs % 86_400;
    let mut out = *b"00000000T000000Z";
    put(&mut out, 0, 4, year);
    put(&mut out, 4, 2, month);
    put(&mut out, 6, 2, day);
    put(&mut out, 9, 2, secs / 3600);
    put(&mut out, 11, 2, secs / 60 % 60);
    put(&mut out, 13, 2, secs % 60);
    out
}

/// `Thu, 12 Nov 2026 00:00:00 GMT` for a Unix time in seconds: the HTTP date
/// form Azure wants in `x-ms-date`.
pub fn http_date(unix_secs: u64) -> [u8; 29] {
    let (year, month, day, weekday) = civil(unix_secs / 86_400);
    let secs = unix_secs % 86_400;
    let mut out = *b"Www, 00 Mmm 0000 00:00:00 GMT";
    out[..3].copy_from_slice(&b"SunMonTueWedThuFriSat"[weekday * 3..weekday * 3 + 3]);
    let m = (month - 1) as usize * 3;
    out[8..11].copy_from_slice(&b"JanFebMarAprMayJunJulAugSepOctNovDec"[m..m + 3]);
    put(&mut out, 5, 2, day);
    put(&mut out, 12, 4, year);
    put(&mut out, 17, 2, secs / 3600);
    put(&mut out, 20, 2, secs / 60 % 60);
    put(&mut out, 23, 2, secs % 60);
    out
}

/// The Unix time of an HTTP date in the form [`http_date`] writes, which is
/// the form `Last-Modified` uses. `None` for anything else.
pub fn parse_http_date(text: &[u8]) -> Option<u64> {
    if text.len() != 29 || &text[3..5] != b", " || &text[25..] != b" GMT" {
        return None;
    }
    let number = |at: usize, width: usize| -> Option<u64> {
        text[at..at + width].iter().try_fold(0u64, |n, d| {
            d.is_ascii_digit().then(|| n * 10 + u64::from(d - b'0'))
        })
    };
    let separators = [(7, b' '), (11, b' '), (16, b' '), (19, b':'), (22, b':')];
    if separators.iter().any(|(at, b)| text[*at] != *b) {
        return None;
    }
    let month = b"JanFebMarAprMayJunJulAugSepOctNovDec"
        .chunks(3)
        .position(|m| m == &text[8..11])? as u64
        + 1;
    let (day, year) = (number(5, 2)?, number(12, 4)?);
    let (hour, minute, second) = (number(17, 2)?, number(20, 2)?, number(23, 2)?);
    unix(year, month, day, (hour, minute, second))
}

/// The Unix time of a `YYYYMMDDTHHMMSSZ` timestamp, the form
/// [`amz_date`] writes and SigV4's `x-amz-date` carries. `None` for
/// anything else, a day that does not exist included.
pub fn parse_amz_date(text: &[u8]) -> Option<u64> {
    if text.len() != 16 || text[8] != b'T' || text[15] != b'Z' {
        return None;
    }
    let number = |at: usize, width: usize| -> Option<u64> {
        text[at..at + width].iter().try_fold(0u64, |n, d| {
            d.is_ascii_digit().then(|| n * 10 + u64::from(d - b'0'))
        })
    };
    let (year, month, day) = (number(0, 4)?, number(4, 2)?, number(6, 2)?);
    let (hour, minute, second) = (number(9, 2)?, number(11, 2)?, number(13, 2)?);
    if !(1..=12).contains(&month) {
        return None;
    }
    unix(year, month, day, (hour, minute, second))
}

/// The Unix time of a date and a time of day, a leap second read as the
/// second before it. `None` before 1970 and for a day or a time that does
/// not exist.
fn unix(year: u64, month: u64, day: u64, (hour, minute, second): (u64, u64, u64)) -> Option<u64> {
    if year < 1970 || day == 0 || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    // Days-from-civil, the inverse of `civil`.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y / 400;
    let yoe = y % 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = (era * 146_097 + doe).checked_sub(719_468)?;
    // A day that does not exist in that month does not survive the round trip.
    let back = civil(days);
    if (back.0, back.1, back.2) != (year, month, day) {
        return None;
    }
    Some(days * 86_400 + hour * 3600 + minute * 60 + second.min(59))
}

/// Largest Unix timestamp representable as a 4-digit ISO-8601 year
/// (`9999-12-31T23:59:59Z`). [`Retention::new`](crate::object_lock::Retention::new)
/// and [`Options::object_lock_retain_until_date`](crate::options::Options::object_lock_retain_until_date)
/// refuse retain-until instants past it.
pub const ISO8601_MAX_SECS: u64 = 253_402_300_799;

/// `YYYY-MM-DDTHH:MM:SSZ` for a Unix time in seconds, as S3 Object Lock
/// uses in `x-amz-object-lock-retain-until-date` and `<RetainUntilDate>`.
/// Instants past `9999-12-31T23:59:59Z` clamp to `9999-12-31T23:59:59Z`;
/// the Object Lock constructors refuse such instants, so a caller's date is
/// never sent changed.
pub fn iso8601_utc(unix_secs: u64) -> [u8; 20] {
    let clamped = unix_secs.min(ISO8601_MAX_SECS);
    let (year, month, day, _) = civil(clamped / 86_400);
    let secs = clamped % 86_400;
    let mut out = *b"0000-00-00T00:00:00Z";
    put(&mut out, 0, 4, year);
    put(&mut out, 5, 2, month);
    put(&mut out, 8, 2, day);
    put(&mut out, 11, 2, secs / 3600);
    put(&mut out, 14, 2, secs / 60 % 60);
    put(&mut out, 17, 2, secs % 60);
    out
}

/// Parse `width` ASCII digits starting at `at`.
fn digits_at(text: &[u8], at: usize, width: usize) -> Option<u64> {
    text.get(at..at + width)?.iter().try_fold(0u64, |n, d| {
        d.is_ascii_digit().then(|| n * 10 + u64::from(d - b'0'))
    })
}

/// The Unix time of an ISO-8601 UTC timestamp: `YYYY-MM-DDTHH:MM:SS[.f+]Z`.
/// A non-zero fraction rounds up to the next whole second (but not past
/// `9999-12-31T23:59:59Z`), so a retain-until date read back and sent again
/// never shortens a retention S3 stored with millisecond precision.
/// `None` for invalid calendar dates, invalid times, pre-1970 instants, >9
/// fractional digits, or malformed syntax.
pub fn parse_iso8601_utc(text: &[u8]) -> Option<u64> {
    if text.len() < 20
        || text[4] != b'-'
        || text[7] != b'-'
        || text[10] != b'T'
        || text[13] != b':'
        || text[16] != b':'
    {
        return None;
    }
    let (year, month, day) = (
        digits_at(text, 0, 4)?,
        digits_at(text, 5, 2)?,
        digits_at(text, 8, 2)?,
    );
    if !(1..=12).contains(&month) {
        return None;
    }
    let (hour, minute, second) = (
        digits_at(text, 11, 2)?,
        digits_at(text, 14, 2)?,
        digits_at(text, 17, 2)?,
    );
    let mut rest = &text[19..];
    let mut part = false;
    if let Some(after_dot) = rest.strip_prefix(b".") {
        let frac_len = after_dot.iter().take_while(|b| b.is_ascii_digit()).count();
        if !(1..=9).contains(&frac_len) {
            return None;
        }
        part = after_dot[..frac_len].iter().any(|d| *d != b'0');
        rest = &after_dot[frac_len..];
    }
    if rest != b"Z" {
        return None;
    }
    let whole = unix(year, month, day, (hour, minute, second))?;
    Some((whole + u64::from(part)).min(ISO8601_MAX_SECS))
}

/// Add `years` calendar years to a UTC Unix timestamp, clamping Feb 29 to
/// Feb 28 in non-leap target years. `None` on overflow past year 9999.
pub fn add_utc_years(unix_secs: u64, years: u32) -> Option<u64> {
    let (year, month, day, _) = civil(unix_secs / 86_400);
    let new_year = year.checked_add(u64::from(years))?;
    if new_year > 9999 {
        return None;
    }
    let is_leap = new_year.is_multiple_of(4)
        && (!new_year.is_multiple_of(100) || new_year.is_multiple_of(400));
    let new_day = if month == 2 && day == 29 && !is_leap {
        28
    } else {
        day
    };
    let day_secs = unix(new_year, month, new_day, (0, 0, 0))?;
    day_secs.checked_add(unix_secs % 86_400)
}

#[cfg(test)]
mod tests;
