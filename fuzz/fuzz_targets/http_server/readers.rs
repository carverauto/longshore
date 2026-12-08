// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The server's own reader and writer of XML text and its reader of
//! dates, fed the input directly.

use super::server;

/// XML text as the server escapes it.
pub fn escape(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 6);
    for b in text {
        match server::reference(*b) {
            Some(escaped) => out.extend_from_slice(escaped),
            None => out.push(*b),
        }
    }
    out
}

/// XML text as the server reads it.
pub fn unescape(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![0u8; text.len()];
    let n = server::unescape(text, &mut out)?;
    out.truncate(n);
    Some(out)
}

/// The server's reader of XML text: never longer, the identity on text
/// with no reference, and the inverse of its escaping.
pub fn xml(data: &[u8]) {
    let mut out = vec![0u8; data.len()];
    if let Some(n) = server::unescape(data, &mut out) {
        assert!(n <= data.len());
        if !data.contains(&b'&') {
            assert_eq!(&out[..n], data);
        }
    } else {
        assert!(data.contains(&b'&'), "text without a reference refused");
    }
    assert_eq!(unescape(&escape(data)).as_deref(), Some(data));
}

/// The server's reader of IMF-fixdates: a date it reads is written back
/// as it was, but for a leap second, which reads as the next minute's
/// first. The day of the week is not checked against the date.
pub fn dates(data: &[u8]) {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let Some(t) = server::imf_fixdate(data) else {
        return;
    };
    assert!(data.len() == 29 && data.ends_with(b" GMT"));
    if &data[23..25] == b"60" {
        return;
    }
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let written = format!(
        "{}, {day:02} {} {year:04} {:02}:{:02}:{:02} GMT",
        String::from_utf8_lossy(&data[..3]),
        MONTHS[month as usize - 1],
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    );
    assert_eq!(written.as_bytes(), data);
}
