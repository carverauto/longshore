// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The answers a cache writes itself, in S3's form: a status, and an XML
//! error body a client's SDK reads the code from.

/// Why the cache refuses a request.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Refusal {
    /// It cannot serve the request now: 503 `SlowDown`, with a hint of
    /// when to try again. S3 clients retry it.
    Busy,
    /// What arrived cannot be read as a request: 400.
    Bad,
}

const BUSY_BODY: &[u8] = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<Error><Code>SlowDown</Code><Message>Please reduce your request rate.</Message></Error>";

const BAD_BODY: &[u8] = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<Error><Code>BadRequest</Code><Message>The request could not be read.</Message></Error>";

/// The lengths below are those of the bodies above; `tests/units` reads
/// every answer back to check them.
const BUSY_HEAD: &[u8] = b"HTTP/1.1 503 Service Unavailable\r\n\
Content-Type: application/xml\r\n\
Content-Length: 126\r\n\
Retry-After: 1\r\n";

const BAD_HEAD: &[u8] = b"HTTP/1.1 400 Bad Request\r\n\
Content-Type: application/xml\r\n\
Content-Length: 126\r\n";

const CLOSE: &[u8] = b"Connection: close\r\n";

impl Refusal {
    const fn head(self) -> &'static [u8] {
        match self {
            Refusal::Busy => BUSY_HEAD,
            Refusal::Bad => BAD_HEAD,
        }
    }

    const fn body(self) -> &'static [u8] {
        match self {
            Refusal::Busy => BUSY_BODY,
            Refusal::Bad => BAD_BODY,
        }
    }
}

/// Write the answer `what` at the start of `buf`, which holds at least
/// [`HEAD_MIN`](crate::HEAD_MIN) bytes, as every answer fits in
/// (`tests/units` writes each): with `Connection: close` if `close`, and
/// without its body if `bodiless`, as the answer to a `HEAD` is. Its
/// length.
pub(crate) fn write(buf: &mut [u8], what: Refusal, close: bool, bodiless: bool) -> u32 {
    let no: &[u8] = b"";
    let parts = [
        what.head(),
        if close { CLOSE } else { no },
        b"\r\n",
        if bodiless { no } else { what.body() },
    ];
    let mut at = 0;
    for part in parts {
        buf[at..at + part.len()].copy_from_slice(part);
        at += part.len();
    }
    at as u32
}
