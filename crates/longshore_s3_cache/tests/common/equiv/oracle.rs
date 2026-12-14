// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! An answer read off the wire, and whether it is one a version allowed
//! to the read could give: the whole content of the named range of that
//! one version, its ETag and size, its absence, or an error.

use super::history::Held;
use super::script::Shape;

/// An answer as a client received it.
pub struct Answer<'a> {
    pub status: u16,
    pub length: Option<u64>,
    /// `Content-Range`: first, last and the object's size.
    pub range: Option<(u64, u64, u64)>,
    pub etag: Option<&'a str>,
    /// Every other header line, in order: what describes the object.
    pub lines: Vec<(&'a str, &'a str)>,
    pub body: &'a [u8],
}

impl Answer<'_> {
    /// Whether its body is all its `Content-Length` says.
    pub fn whole(&self) -> bool {
        self.length == Some(self.body.len() as u64)
    }
}

/// The answer in `bytes`; `None` if they hold no whole head.
pub fn parse(bytes: &[u8]) -> Option<Answer<'_>> {
    let end = bytes.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let head = core::str::from_utf8(&bytes[..end]).ok()?;
    let mut lines = head.split("\r\n");
    let status = lines
        .next()?
        .strip_prefix("HTTP/1.1 ")?
        .get(..3)?
        .parse()
        .ok()?;
    let mut answer = Answer {
        status,
        length: None,
        range: None,
        etag: None,
        lines: Vec::new(),
        body: &bytes[end..],
    };
    for line in lines {
        let Some((name, value)) = line.split_once(": ") else {
            continue;
        };
        match name.to_ascii_lowercase().as_str() {
            "content-length" => answer.length = value.parse().ok(),
            "etag" => answer.etag = Some(value),
            "content-range" => answer.range = content_range(value),
            // The answer's own, not the object's: of the connection, or
            // naming the request the origin answered, when it was asked.
            "accept-ranges" | "connection" | "date" | "server" | "x-amz-request-id"
            | "x-amz-id-2" => {}
            _ => answer.lines.push((name, value)),
        }
    }
    Some(answer)
}

/// `bytes FIRST-LAST/SIZE`.
fn content_range(value: &str) -> Option<(u64, u64, u64)> {
    let (span, size) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (first, last) = span.split_once('-')?;
    Some((first.parse().ok()?, last.parse().ok()?, size.parse().ok()?))
}

/// The ETag the in-tree origin gives `bytes`: its length and an FNV-1a
/// hash of them, in hex.
pub fn tag(bytes: &[u8]) -> String {
    let mut hash = 0x811c_9dc5u32;
    for b in bytes {
        hash = (hash ^ u32::from(*b)).wrapping_mul(0x0100_0193);
    }
    format!(
        "\"{:016X}\"",
        ((bytes.len() as u64) << 32) | u64::from(hash)
    )
}

/// What an answer to a read was.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Judged {
    /// Bytes, an ETag and a size, or a 416, of one allowed version.
    Served,
    /// A 404, of an allowed absence.
    Absent,
    /// Of an allowed version, and cut short: a response ended as failed.
    Cut,
    /// An error status: the cache could not answer.
    Error(u16),
    /// No whole head came.
    Lost,
}

/// Whether `answer` to a read asking `shape` is one `held` could give:
/// `Some(judged)`, or `None` if not. With `passed`, a read the origin
/// answered and the cache passed on as it came, a 206 may describe less
/// than the range asked, inside it, as its `Content-Range` says, and a
/// read of a range may be answered with a 200 of the whole version:
/// what an origin that misbehaves sends.
fn one((shape, passed): (Shape, bool), answer: &Answer<'_>, held: &Held) -> Option<Judged> {
    let Some(bytes) = held.body.as_deref() else {
        return (answer.status == 404).then_some(Judged::Absent);
    };
    let len = bytes.len() as u64;
    // Of the version, and described as the origin describes it, every
    // line and in order; a name in any case, as HTTP reads it.
    let as_given = |lines: &Vec<(String, String)>| {
        answer.lines.len() == lines.len()
            && answer
                .lines
                .iter()
                .zip(lines)
                .all(|((n, v), (name, value))| n.eq_ignore_ascii_case(name) && v == value)
    };
    let described = held.lines.iter().any(as_given);
    let etag = answer.etag == Some(held.etag.as_str()) && described;
    let (first, last) = match (shape, answer.status) {
        (Shape::Head, 200) => {
            let fits = etag && answer.length == Some(len) && answer.body.is_empty();
            return fits.then_some(Judged::Served);
        }
        (Shape::Part(range), 416) => {
            return range.resolve(len).is_none().then_some(Judged::Served);
        }
        (Shape::Whole, 200) => (0, len - 1),
        (Shape::Part(_), 200) if passed => (0, len - 1),
        (Shape::Part(range), 206) => {
            let (first, last) = range.resolve(len)?;
            match answer.range? {
                (from, to, size) if (from, to) == (first, last) && size == len => (from, to),
                (from, to, size) if passed && size == len && first <= from && to <= last => {
                    (from <= to).then_some((from, to))?
                }
                _ => return None,
            }
        }
        (Shape::Whole | Shape::Head | Shape::Part(_), _) => return None,
    };
    let want = &bytes[first as usize..=last as usize];
    let fits = etag && answer.length == Some(want.len() as u64) && want.starts_with(answer.body);
    let judged = if answer.whole() {
        Judged::Served
    } else {
        Judged::Cut
    };
    fits.then_some(judged)
}

/// Judge `answer` to a read asking `shape`, against the versions it may
/// be of, `allowed`, and every version of its key, `all`, for a report;
/// with the version it is of, if it is of one. `passed`: the read is
/// answered as the origin answered it (`one`).
pub fn judge<'h>(
    shape: (Shape, bool),
    answer: Option<&Answer<'_>>,
    allowed: &[&'h Held],
    all: &[Held],
) -> Result<(Judged, Option<&'h Held>), String> {
    let Some(answer) = answer else {
        return Ok((Judged::Lost, None));
    };
    if answer.length.is_some_and(|n| answer.body.len() as u64 > n) {
        return Err(format!(
            "{} bytes after an answer of {:?}: more than one answer",
            answer.body.len(),
            answer.length
        ));
    }
    if (500..600).contains(&answer.status) {
        return Ok((Judged::Error(answer.status), None));
    }
    let fits = |h: &&'h Held| one(shape, answer, h).map(|judged| (judged, Some(*h)));
    if let Some(found) = allowed.iter().find_map(fits) {
        return Ok(found);
    }
    let of = all.iter().position(|h| one(shape, answer, h).is_some());
    Err(match of {
        Some(n) => format!(
            "a {} of version {n}, which the mode does not allow",
            answer.status
        ),
        None => format!(
            "a {} of {} bytes, ETag {:?}, range {:?}, lines {:?}: of no version",
            answer.status,
            answer.body.len(),
            answer.etag,
            answer.range,
            answer.lines
        ),
    })
}
