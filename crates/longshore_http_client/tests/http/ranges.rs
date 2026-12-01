// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The in-tree server's answers to a GET of a range, and the three ways it
//! is scripted to answer one wrongly: half the range, the whole object, and
//! a body cut short. Other crates' tests lean on these answers being what
//! their names say.

#[cfg(test)]
mod common;
use common::*;
use longshore_http_client::server::Behavior;

const LEN: u32 = 1000;

/// What a response says of itself, and the body it brought.
#[derive(Debug, PartialEq, Eq)]
struct Answer {
    status: u16,
    content_range: Option<String>,
    content_length: Option<u64>,
    body: Vec<u8>,
}

/// A world whose server holds the `LEN` bytes of `/k`, and those bytes.
/// None of them is zero, which is what `ask` leaves where no answer wrote.
#[cfg(test)]
fn world_with_object(seed: u64) -> (World, Vec<u8>) {
    let mut w = world(seed, Faults::default());
    let object: Vec<u8> = (0..LEN).map(|i| 1 + (i % 251) as u8).collect();
    w.io.buf(TX)[..object.len()].copy_from_slice(&object);
    ok(200, 0)(w.request("PUT", "/k", Some(LEN)));
    assert_eq!(w.server.object("/k"), Some(&object[..]));
    (w, object)
}

/// One request for `/k`, start to finish: for bytes `first..=last` of it
/// when a range is given.
#[cfg(test)]
fn ask(w: &mut World, method: &str, range: Option<(u32, u32)>) -> Result<Response, Error> {
    let value = range.map_or_else(String::new, |(first, last)| format!("bytes={first}-{last}"));
    let with_range = [("range", value.as_bytes())];
    let headers: &[(&str, &[u8])] = if range.is_some() { &with_range } else { &[] };
    let req = Request::new(method, "/k", "objects.test", 0, ADDR)
        .with_headers(headers)
        .with_response_buf(Some(RX));
    w.io.buf(RX).fill(0);
    let n = w.done.len();
    w.client.start(&mut w.io, 500 + n as u64, &req).unwrap();
    w.run_until_done(n + 1);
    w.done[n].result()
}

/// As [`ask`], for a request that is answered.
#[cfg(test)]
fn answer(w: &mut World, method: &str, range: Option<(u32, u32)>) -> Answer {
    let r = ask(w, method, range).expect("a response");
    Answer {
        status: r.status(),
        content_range: header(w, r.conn(), "content-range"),
        content_length: w.client.content_length(r.conn()),
        body: w.io.buf(RX)[..r.body_len() as usize].to_vec(),
    }
}

/// A header of the last response `conn` served, as text.
#[cfg(test)]
fn header(w: &mut World, conn: u32, name: &str) -> Option<String> {
    let value = w.client.header(&mut w.io, conn, name)?;
    Some(String::from_utf8_lossy(value).into_owned())
}

/// The answer that carries bytes `first..=last` of `object` as a range of it.
#[cfg(test)]
fn partial(object: &[u8], first: u32, last: u32) -> Answer {
    Answer {
        status: 206,
        content_range: Some(format!("bytes {first}-{last}/{}", object.len())),
        content_length: Some(u64::from(last - first + 1)),
        body: object[first as usize..=last as usize].to_vec(),
    }
}

/// The answer that is all of `object`: with its bytes to a GET, and to a
/// HEAD their number alone.
#[cfg(test)]
fn whole(object: &[u8], method: &str) -> Answer {
    Answer {
        status: 200,
        content_range: None,
        content_length: Some(object.len() as u64),
        body: if method == "GET" {
            object.to_vec()
        } else {
            Vec::new()
        },
    }
}

/// `HalfRange` answers with the first half of the range asked for, the
/// larger half of an odd number of bytes, and a head that describes the
/// bytes it sent.
#[test]
fn half_range_serves_the_first_half_of_the_range_and_says_so() {
    let (mut w, object) = world_with_object(11);
    // The range asked for, the last byte of its half, and the last byte
    // served when nothing is scripted.
    for (first, last, half, usual) in [
        (100, 199, 149, 199),
        (100, 200, 150, 200),
        (0, LEN - 1, 499, LEN - 1),
        (10, 11, 10, 11),
        // One byte is served as it is.
        (7, 7, 7, 7),
        // A range past the object's end is cut to the end first, and
        // then halved.
        (900, 5000, 949, LEN - 1),
        (LEN - 1, 5000, LEN - 1, LEN - 1),
    ] {
        w.server.script(Behavior::HalfRange);
        assert_eq!(
            answer(&mut w, "GET", Some((first, last))),
            partial(&object, first, half),
            "half of {first}-{last}"
        );
        // Scripted for one request: the next is served as asked.
        assert_eq!(
            answer(&mut w, "GET", Some((first, last))),
            partial(&object, first, usual),
            "{first}-{last} once more"
        );
    }
    assert_eq!(w.client.connects(), 1, "no answer cost the connection");
}

/// Only a GET of a range is halved. Any other request scripted with it is
/// served as usual, and uses the script up: a HEAD of a range as S3
/// answers it, 206 with the range's length and no bytes.
#[test]
fn half_range_leaves_a_get_of_the_whole_object_and_a_head_alone() {
    let (mut w, object) = world_with_object(12);
    for (method, range) in [("GET", None), ("HEAD", None), ("HEAD", Some((100, 199)))] {
        w.server.script(Behavior::HalfRange);
        let usual = match range {
            Some((first, last)) => Answer {
                body: Vec::new(),
                ..partial(&object, first, last)
            },
            None => whole(&object, method),
        };
        assert_eq!(answer(&mut w, method, range), usual, "{method} {range:?}");
        assert_eq!(
            answer(&mut w, "GET", Some((100, 199))),
            partial(&object, 100, 199),
            "the GET of a range after {method} {range:?}"
        );
    }
}

/// `IgnoreRange` answers a GET of a range as a server that knows no
/// ranges does: status 200, no `Content-Range`, and every byte.
#[test]
fn ignore_range_serves_the_whole_object_with_status_200() {
    let (mut w, object) = world_with_object(13);
    for (first, last) in [(100, 199), (7, 7), (0, LEN - 1), (900, 5000)] {
        w.server.script(Behavior::IgnoreRange);
        assert_eq!(
            answer(&mut w, "GET", Some((first, last))),
            whole(&object, "GET"),
            "{first}-{last} ignored"
        );
        // Scripted for one request: the next is a range again.
        assert_eq!(
            answer(&mut w, "GET", Some((first, last))),
            partial(&object, first, last.min(LEN - 1)),
            "{first}-{last} once more"
        );
    }
    // With no range to ignore, the answer is the usual one.
    for (method, range) in [("GET", None), ("HEAD", Some((100, 199)))] {
        w.server.script(Behavior::IgnoreRange);
        assert_eq!(
            answer(&mut w, method, range),
            whole(&object, method),
            "{method} {range:?}"
        );
    }
    assert_eq!(
        answer(&mut w, "GET", Some((100, 199))),
        partial(&object, 100, 199)
    );
    assert_eq!(w.client.connects(), 1, "no answer cost the connection");
}

/// Half a range and the whole object in place of one name the object as
/// every answer does, by the entity tag it has.
#[test]
fn a_scripted_answer_to_a_range_carries_the_entity_tag_of_the_object() {
    let (mut w, _) = world_with_object(14);
    let head = ask(&mut w, "HEAD", None).expect("a response");
    let tag = header(&mut w, head.conn(), "etag");
    assert!(tag.is_some(), "the object has an entity tag");
    for behavior in [Behavior::Normal, Behavior::HalfRange, Behavior::IgnoreRange] {
        w.server.script(behavior);
        let r = ask(&mut w, "GET", Some((100, 199))).expect("a response");
        assert_eq!(header(&mut w, r.conn(), "etag"), tag, "{behavior:?}");
    }
}

/// `TruncateBody` cuts a range short as it does an object: the head
/// announces every byte that was asked for and that the connection will
/// close, the first half of them arrive, and the request ends as closed.
#[test]
fn a_truncated_range_ends_the_request_as_a_truncated_object_does() {
    for (range, status, content_range, announced, arrive) in CUTS {
        let (mut w, object) = world_with_object(15);
        w.server.script(Behavior::TruncateBody);
        assert_eq!(
            ask(&mut w, "GET", range),
            Err(Error::Closed { reused: true }),
            "{range:?}"
        );
        // The one connection there is served it, and keeps the head.
        assert_eq!(w.client.connects(), 1, "{range:?}");
        assert_eq!(status_line(&mut w, 0), status, "{range:?}");
        assert_eq!(
            (
                header(&mut w, 0, "content-range").as_deref(),
                w.client.content_length(0),
                header(&mut w, 0, "connection").as_deref(),
            ),
            (content_range, Some(u64::from(announced)), Some("close")),
            "{range:?}"
        );
        let first = range.map_or(0, |(a, _)| a) as usize;
        let (got, missing) = w.io.buf(RX)[..announced as usize].split_at(arrive as usize);
        assert_eq!(got, &object[first..first + arrive as usize], "{range:?}");
        assert!(missing.iter().all(|b| *b == 0), "{range:?}: more arrived");
        // Scripted for one request: the next is served whole, on a new
        // connection.
        w.settle(50);
        let usual = range.map_or_else(
            || whole(&object, "GET"),
            |(a, b)| partial(&object, a, b.min(LEN - 1)),
        );
        assert_eq!(answer(&mut w, "GET", range), usual, "{range:?} once more");
        assert_eq!((w.client.connects(), w.client.in_flight()), (2, 0));
    }
}

const PARTIAL: &str = "HTTP/1.1 206 Partial Content";

/// What is asked for and cut short, the status line and `Content-Range`
/// of the answer, the bytes it announces and the bytes that arrive.
type Cut = (
    Option<(u32, u32)>,
    &'static str,
    Option<&'static str>,
    u32,
    u32,
);

const CUTS: [Cut; 5] = [
    (None, "HTTP/1.1 200 OK", None, LEN, LEN / 2),
    (
        Some((100, 199)),
        PARTIAL,
        Some("bytes 100-199/1000"),
        100,
        50,
    ),
    (
        Some((100, 200)),
        PARTIAL,
        Some("bytes 100-200/1000"),
        101,
        50,
    ),
    // A range past the object's end is cut to the end first.
    (
        Some((900, 5000)),
        PARTIAL,
        Some("bytes 900-999/1000"),
        100,
        50,
    ),
    // Half of one byte is none: the head, and then the close.
    (Some((7, 7)), PARTIAL, Some("bytes 7-7/1000"), 1, 0),
];

/// The status line of the last response `conn` served.
#[cfg(test)]
fn status_line(w: &mut World, conn: u32) -> String {
    let n = w.client.copy_head(&mut w.io, conn, TX) as usize;
    let head = String::from_utf8_lossy(&w.io.buf(TX)[..n]).into_owned();
    head.lines().next().unwrap_or("").to_string()
}
