// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The answers a cache writes itself, in S3's form: a status, and an XML
//! error body a client's SDK reads the code from.

use crate::answer::{content_range, decimal, RANGE_MOST};
use crate::request::RequestError;

/// Why the cache refuses a request.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Refusal {
    /// It cannot serve the request now: 503 `SlowDown`, with a hint of
    /// when to try again. S3 clients retry it.
    Busy,
    /// What arrived cannot be read as a request: 400.
    Bad,
    /// The signature, the key or its rights do not allow the request:
    /// 403 `AccessDenied`, which says nothing of the object.
    Denied,
    /// The object is not there: 404 `NoSuchKey`.
    NoSuchKey,
    /// The range starts at or past the end of an object of `size` bytes:
    /// 416 `InvalidRange`, with `Content-Range: bytes */<size>`. The only
    /// answer whose head carries a number of the request's, so the only
    /// one whose length varies.
    Unsatisfiable { size: u64 },
    /// A condition of the request did not hold: 412
    /// `PreconditionFailed`.
    PreconditionFailed,
    /// The request asks for what the cache does not serve, such as a
    /// presigned query or an `aws-chunked` body: 501 `NotImplemented`.
    NotImplemented,
    /// A body larger than the cache takes in one request: 400
    /// `EntityTooLarge`.
    TooLarge,
    /// A write whose body's length is not declared: 411
    /// `MissingContentLength`.
    LengthRequired,
    /// The cache failed: 500 `InternalError`, which S3 clients retry.
    Internal,
    /// The origin gave no answer: 503 `ServiceUnavailable`, with a hint
    /// of when to try again. S3 clients retry it.
    Unavailable,
}

/// What an answer is made of: its status line, its code and message, and
/// whether it says when to try again.
struct Parts {
    status: &'static [u8],
    code: &'static [u8],
    message: &'static [u8],
    retry: bool,
}

const fn parts(
    status: &'static str,
    code: &'static str,
    message: &'static str,
    retry: bool,
) -> Parts {
    Parts {
        status: status.as_bytes(),
        code: code.as_bytes(),
        message: message.as_bytes(),
        retry,
    }
}

const XML: &[u8] = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>";
const MID: &[u8] = b"</Code><Message>";
const END: &[u8] = b"</Message></Error>";

impl Refusal {
    const fn parts(self) -> Parts {
        match self {
            Refusal::Busy => parts(
                "503 Service Unavailable",
                "SlowDown",
                "Please reduce your request rate.",
                true,
            ),
            Refusal::Bad => parts(
                "400 Bad Request",
                "BadRequest",
                "The request could not be read.",
                false,
            ),
            Refusal::Denied => parts("403 Forbidden", "AccessDenied", "Access Denied", false),
            Refusal::NoSuchKey => parts(
                "404 Not Found",
                "NoSuchKey",
                "The specified key does not exist.",
                false,
            ),
            Refusal::Unsatisfiable { .. } => parts(
                "416 Requested Range Not Satisfiable",
                "InvalidRange",
                "The requested range is not satisfiable",
                false,
            ),
            Refusal::PreconditionFailed => parts(
                "412 Precondition Failed",
                "PreconditionFailed",
                "At least one of the pre-conditions you specified did not hold",
                false,
            ),
            Refusal::NotImplemented => parts(
                "501 Not Implemented",
                "NotImplemented",
                "A header or query you provided implies functionality that is not implemented",
                false,
            ),
            Refusal::TooLarge => parts(
                "400 Bad Request",
                "EntityTooLarge",
                "Your proposed upload exceeds the maximum allowed object size.",
                false,
            ),
            Refusal::LengthRequired => parts(
                "411 Length Required",
                "MissingContentLength",
                "You must provide the Content-Length HTTP header.",
                false,
            ),
            Refusal::Internal => parts(
                "500 Internal Server Error",
                "InternalError",
                "We encountered an internal error. Please try again.",
                false,
            ),
            Refusal::Unavailable => parts(
                "503 Service Unavailable",
                "ServiceUnavailable",
                "Service is unable to handle request.",
                true,
            ),
        }
    }
}

impl From<RequestError> for Refusal {
    /// The answer to a request that names nothing the cache can act on:
    /// 501 for a signing style not served, 403 for a bucket the cache
    /// does not know (as for a key that may not read it), 400 for the
    /// rest.
    fn from(error: RequestError) -> Refusal {
        match error {
            RequestError::Presigned | RequestError::AwsChunked => Refusal::NotImplemented,
            RequestError::NoBucket => Refusal::Denied,
            RequestError::BadTarget
            | RequestError::NoKey
            | RequestError::KeyTooLong
            | RequestError::BadKey
            | RequestError::BadArgument => Refusal::Bad,
        }
    }
}

/// Write the answer `what` at the start of `buf`, which holds at least
/// [`HEAD_MIN`](crate::HEAD_MIN) bytes, as every answer fits in
/// (`tests/units` and `refusal_tests.rs` write each): with `Connection:
/// close` if `close`, and without its body if `bodiless`, as the answer
/// to a `HEAD` is. Its length.
pub(crate) fn write(buf: &mut [u8], what: Refusal, close: bool, bodiless: bool) -> u32 {
    let p = what.parts();
    let body_len = XML.len() + p.code.len() + MID.len() + p.message.len() + END.len();
    let (mut digits, mut range) = ([0u8; 20], [0u8; RANGE_MOST]);
    let mut at = 0;
    let mut put = |part: &[u8]| {
        buf[at..at + part.len()].copy_from_slice(part);
        at += part.len();
    };
    put(b"HTTP/1.1 ");
    put(p.status);
    put(b"\r\nContent-Type: application/xml\r\nContent-Length: ");
    put(decimal(body_len as u64, &mut digits));
    put(b"\r\n");
    if p.retry {
        put(b"Retry-After: 1\r\n");
    }
    if let Refusal::Unsatisfiable { size } = what {
        put(b"Content-Range: ");
        put(content_range(&mut range, None, size));
        put(b"\r\n");
    }
    if close {
        put(b"Connection: close\r\n");
    }
    put(b"\r\n");
    if !bodiless {
        for part in [XML, p.code, MID, p.message, END] {
            put(part);
        }
    }
    at as u32
}

#[cfg(test)]
#[path = "refusal_tests.rs"]
mod tests;
