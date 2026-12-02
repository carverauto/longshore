// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The head of the answer to a read, written into a buffer: the status,
//! the fields of the answer's own (its length, its range, the ETag), and
//! every header line that describes the object as the origin sent it
//! (`heads`), each where S3 sends it. Its body, if any, is sent after it
//! from the chunks.

use crate::heads::{self, Sent};
use longshore_http_client::head::HeadWriter;

/// The most bytes the head of an answer to a read takes beside the lines
/// that describe its object: its status line, `Content-Length`,
/// `Accept-Ranges`, `Content-Range`, an ETag of the longest a store
/// keeps, `Connection: close` and the blank line, rounded up. An answer
/// buffer holds this and the most lines a path keeps.
pub(crate) const READ_OWN: u32 = 512;

/// The status of the answer to a read.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum ReadStatus {
    /// 200, the whole object.
    Ok,
    /// 206, one range of it.
    Partial,
    /// 304, nothing: the client's copy is current.
    NotModified,
}

/// What the head of the answer to a read says.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct ReadHead<'a> {
    pub(crate) status: ReadStatus,
    /// The object's ETag, as its header carries it (quotes included).
    pub(crate) etag: &'a [u8],
    /// The length of the body a GET is sent, which the answer to a HEAD
    /// says too: the object's size, or the range's length. Not written
    /// for a 304.
    pub(crate) length: u64,
    /// The range sent, `(first, last, size)`, for a 206; ignored for any
    /// other status.
    pub(crate) range: Option<(u64, u64, u64)>,
    /// The lines that describe the object, `name: value\r\n` each, in
    /// the order the origin sent them: those S3 sends with this answer
    /// are written.
    pub(crate) heads: &'a [u8],
    /// Whether the client asked for the object's checksums, which go
    /// only with the whole object.
    pub(crate) checksums: bool,
    /// Whether the connection closes after the answer.
    pub(crate) close: bool,
}

/// Write the head of `head` at the start of `buf`: its length. None if
/// it does not fit, if the ETag or a line holds a byte a field may not,
/// or if a 206 has no range, a range outside its object, or a length
/// that is not the range's.
pub(crate) fn write_read(buf: &mut [u8], head: &ReadHead<'_>) -> Option<usize> {
    let (code, reason) = match head.status {
        ReadStatus::Ok => (200, "OK"),
        ReadStatus::Partial => (206, "Partial Content"),
        ReadStatus::NotModified => (304, "Not Modified"),
    };
    let mut room = [0u8; RANGE_MOST];
    let range = match (head.status, head.range) {
        (ReadStatus::Partial, Some((first, last, size))) => {
            if first > last || last >= size || head.length != last - first + 1 {
                return None;
            }
            Some(content_range(&mut room, Some((first, last)), size))
        }
        (ReadStatus::Partial, None) => return None,
        (ReadStatus::Ok | ReadStatus::NotModified, _) => None,
    };
    let mut w = HeadWriter::response(buf, code, reason);
    let w = match head.status {
        ReadStatus::Ok | ReadStatus::Partial => w
            .header_u64("Content-Length", head.length)
            .header("Accept-Ranges", b"bytes"),
        ReadStatus::NotModified => &mut w,
    };
    let w = match range {
        Some(range) => w.header("Content-Range", range),
        None => w,
    };
    let w = w.header("ETag", head.etag);
    let sent = match head.status {
        ReadStatus::Ok => Sent::Whole {
            checksums: head.checksums,
        },
        ReadStatus::Partial => Sent::Partial,
        ReadStatus::NotModified => Sent::NotModified,
    };
    for (name, value) in heads::lines(head.heads) {
        if heads::sent_with(name, sent) {
            // A name that is no text is no token: the head is refused.
            let _: &mut HeadWriter<'_> =
                w.header(core::str::from_utf8(name).unwrap_or_default(), value);
        }
    }
    let w = if head.close {
        w.header("Connection", b"close")
    } else {
        w
    };
    w.finish().ok()
}

/// The longest `Content-Range` value: `bytes `, three numbers of 20
/// digits, and their `-` and `/`.
/// Write into `buf` the head of the answer to a read relayed without
/// caching whose body goes in blocks: the status the origin gave its
/// HEAD, and every line of its, as it gave them, `lines`; with the
/// body's `length`. Its length, or `None` if it does not fit.
pub(crate) fn write_origin(
    buf: &mut [u8],
    status: u16,
    lines: &[u8],
    (length, range): (u64, Option<(u64, u64, u64)>),
    close: bool,
) -> Option<usize> {
    let reason = match status {
        200 => "OK",
        206 => "Partial Content",
        _ => return None,
    };
    let mut w = HeadWriter::response(buf, status, reason);
    for (name, value) in heads::lines(lines) {
        let _: &mut HeadWriter<'_> =
            w.header(core::str::from_utf8(name).unwrap_or_default(), value);
    }
    // A range the cache weighed, of an origin that did not.
    let said = heads::lines(lines).any(|(name, _)| name.eq_ignore_ascii_case(b"content-range"));
    let mut room = [0u8; RANGE_MOST];
    let w = match range.filter(|_| status == 206 && !said) {
        Some((first, last, size)) => w.header(
            "Content-Range",
            content_range(&mut room, Some((first, last)), size),
        ),
        None => &mut w,
    };
    let w = w.header_u64("Content-Length", length);
    let w = if close {
        w.header("Connection", b"close")
    } else {
        w
    };
    w.finish().ok()
}

pub(crate) const RANGE_MOST: usize = 6 + 3 * 20 + 2;

/// Write a `Content-Range` value into `out`: `bytes first-last/size`, or
/// `bytes */size` with no range, as a 416 says.
pub(crate) fn content_range(
    out: &mut [u8; RANGE_MOST],
    range: Option<(u64, u64)>,
    size: u64,
) -> &[u8] {
    let mut digits = [0u8; 20];
    let mut at = 0;
    let mut put = |into: &mut [u8; RANGE_MOST], bytes: &[u8]| {
        into[at..at + bytes.len()].copy_from_slice(bytes);
        at += bytes.len();
    };
    put(out, b"bytes ");
    match range {
        Some((first, last)) => {
            put(out, decimal(first, &mut digits));
            put(out, b"-");
            put(out, decimal(last, &mut digits));
        }
        None => put(out, b"*"),
    }
    put(out, b"/");
    put(out, decimal(size, &mut digits));
    &out[..at]
}

/// `n` in decimal, written at the end of `digits`.
pub(crate) fn decimal(mut n: u64, digits: &mut [u8; 20]) -> &[u8] {
    let mut at = digits.len();
    loop {
        at -= 1;
        digits[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            return &digits[at..];
        }
    }
}

#[cfg(test)]
#[path = "answer_tests.rs"]
mod tests;
