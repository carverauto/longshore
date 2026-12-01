// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The answers to calls relayed to the origin, written into a buffer as
//! S3 sends them: the origin's status, its ETag, the document a call's
//! result is (an upload begun, completed, an object copied), and the
//! origin's refusal with its code, in S3's XML error form.
//!
//! A listing's answer is its head alone: its document follows from the
//! chunk the origin's answer landed in.

use longshore_http_client::head::HeadWriter;

/// What the answer to a relayed call says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Reply<'a> {
    /// 200, with the ETag the origin gave the object or the part, if it
    /// gave one.
    Stored(Option<&'a [u8]>),
    /// 204: an object deleted, an upload aborted.
    NoContent,
    /// 200 and the upload's id, in the bucket a client named, at `key`.
    Begun {
        bucket: &'a [u8],
        key: &'a [u8],
        upload: &'a [u8],
    },
    /// 200: the upload is the object at `key`, at the ETag the origin
    /// gave it, if it gave one.
    Completed {
        bucket: &'a [u8],
        key: &'a [u8],
        etag: Option<&'a [u8]>,
    },
    /// 200: the object is copied, to the ETag the origin gave it, if it
    /// gave one.
    Copied(Option<&'a [u8]>),
    /// The head of a listing whose document of this many bytes follows.
    Listing(u32),
    /// The origin refused, with this status and this code; a code of the
    /// status's own if the origin named none.
    Refused { status: u16, code: Option<&'a [u8]> },
}

/// A piece of a document: as it is, or escaped as XML text.
#[derive(Clone, Copy)]
enum Piece<'a> {
    Raw(&'a [u8]),
    Text(&'a [u8]),
}

const XML: &[u8] = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";

/// Write the answer `reply` at the start of `buf`, with `Connection:
/// close` if `close`: its length. A document that does not fit is
/// written without the key it repeats; `None` if even that does not
/// fit, or a value holds a byte a field may not.
pub(crate) fn write(buf: &mut [u8], reply: &Reply<'_>, close: bool) -> Option<u32> {
    write_with(buf, reply, close, true).or_else(|| write_with(buf, reply, close, false))
}

fn write_with(buf: &mut [u8], reply: &Reply<'_>, close: bool, with_key: bool) -> Option<u32> {
    let (status, length) = match *reply {
        Reply::Listing(len) => (200, u64::from(len)),
        Reply::NoContent => (204, 0),
        Reply::Refused { status, .. } => (status, 0),
        Reply::Stored(_) | Reply::Begun { .. } | Reply::Completed { .. } | Reply::Copied(_) => {
            (200, 0)
        }
    };
    let mut pieces = [Piece::Raw(b""); 12];
    let count = document(reply, with_key, &mut pieces);
    let pieces = &pieces[..count];
    let body: usize = pieces.iter().map(|p| piece_len(*p)).sum();
    let mut w = HeadWriter::response(buf, status, reason(status));
    let w = if let Reply::Stored(Some(etag)) = *reply {
        w.header("ETag", etag)
    } else if count > 0 || matches!(reply, Reply::Listing(_)) {
        w.header("Content-Type", b"application/xml")
    } else {
        &mut w
    };
    let w = if status == 503 {
        w.header("Retry-After", b"1")
    } else {
        w
    };
    let w = if status == 204 {
        w
    } else {
        w.header_u64("Content-Length", length + body as u64)
    };
    let w = if close {
        w.header("Connection", b"close")
    } else {
        w
    };
    let head = w.finish().ok()?;
    let out = buf.get_mut(head..head + body)?;
    let mut at = 0;
    for p in pieces {
        at += put(&mut out[at..], *p);
    }
    Some((head + body) as u32)
}

/// The pieces of the document `reply` carries, into `out`: how many.
/// The key a document repeats is left out unless `with_key`.
fn document<'a>(reply: &Reply<'a>, with_key: bool, out: &mut [Piece<'a>; 12]) -> usize {
    use Piece::{Raw, Text};
    let mut n = 0;
    let mut push = |pieces: &[Piece<'a>]| {
        out[n..n + pieces.len()].copy_from_slice(pieces);
        n += pieces.len();
    };
    let key = |key: &'a [u8]| -> [Piece<'a>; 3] {
        let shown = if with_key { key } else { b"" };
        let (open, close): (&[u8], &[u8]) = if with_key {
            (b"<Key>", b"</Key>")
        } else {
            (b"", b"")
        };
        [Raw(open), Text(shown), Raw(close)]
    };
    let etag = |etag: Option<&'a [u8]>| -> [Piece<'a>; 3] {
        match etag {
            Some(etag) => [Raw(b"<ETag>"), Text(etag), Raw(b"</ETag>")],
            None => [Raw(b""); 3],
        }
    };
    match *reply {
        Reply::Begun {
            bucket,
            key: k,
            upload,
        } => {
            push(&[Raw(XML), Raw(b"<InitiateMultipartUploadResult><Bucket>")]);
            push(&[Text(bucket), Raw(b"</Bucket>")]);
            push(&key(k));
            push(&[Raw(b"<UploadId>"), Text(upload)]);
            push(&[Raw(b"</UploadId></InitiateMultipartUploadResult>")]);
        }
        Reply::Completed {
            bucket,
            key: k,
            etag: e,
        } => {
            push(&[Raw(XML), Raw(b"<CompleteMultipartUploadResult><Bucket>")]);
            push(&[Text(bucket), Raw(b"</Bucket>")]);
            push(&key(k));
            push(&etag(e));
            push(&[Raw(b"</CompleteMultipartUploadResult>")]);
        }
        Reply::Copied(e) => {
            push(&[Raw(XML), Raw(b"<CopyObjectResult>")]);
            push(&etag(e));
            push(&[Raw(b"</CopyObjectResult>")]);
        }
        Reply::Refused { status, code } => {
            let code = code.unwrap_or(code_of(status).as_bytes());
            push(&[Raw(XML), Raw(b"<Error><Code>"), Text(code)]);
            push(&[Raw(
                b"</Code><Message>The origin refused the request.</Message></Error>",
            )]);
        }
        Reply::Stored(_) | Reply::NoContent | Reply::Listing(_) => {}
    }
    n
}

/// The bytes `p` takes once written.
fn piece_len(p: Piece<'_>) -> usize {
    match p {
        Piece::Raw(bytes) => bytes.len(),
        Piece::Text(text) => text
            .iter()
            .map(|b| escaped(*b).map_or(1, <[u8]>::len))
            .sum(),
    }
}

/// Write `p` at the start of `out`, which has room: its length.
fn put(out: &mut [u8], p: Piece<'_>) -> usize {
    match p {
        Piece::Raw(bytes) => {
            out[..bytes.len()].copy_from_slice(bytes);
            bytes.len()
        }
        Piece::Text(text) => {
            let mut at = 0;
            for b in text {
                let one = [*b];
                let bytes = escaped(*b).unwrap_or(&one);
                out[at..at + bytes.len()].copy_from_slice(bytes);
                at += bytes.len();
            }
            at
        }
    }
}

/// The character reference XML text writes `b` as, if it needs one.
const fn escaped(b: u8) -> Option<&'static [u8]> {
    match b {
        b'&' => Some(b"&amp;"),
        b'<' => Some(b"&lt;"),
        b'>' => Some(b"&gt;"),
        b'"' => Some(b"&quot;"),
        b'\'' => Some(b"&apos;"),
        _ => None,
    }
}

/// The reason phrase of `status`.
const fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        301 => "Moved Permanently",
        307 => "Temporary Redirect",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        411 => "Length Required",
        412 => "Precondition Failed",
        416 => "Requested Range Not Satisfiable",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

/// The code S3 gives `status` most often, for a refusal whose code the
/// origin did not name.
const fn code_of(status: u16) -> &'static str {
    match status {
        400 => "InvalidRequest",
        403 => "AccessDenied",
        404 => "NoSuchKey",
        405 => "MethodNotAllowed",
        409 => "OperationAborted",
        411 => "MissingContentLength",
        412 => "PreconditionFailed",
        416 => "InvalidRange",
        500 => "InternalError",
        501 => "NotImplemented",
        503 => "ServiceUnavailable",
        _ => "UnknownError",
    }
}

#[cfg(test)]
#[path = "reply_tests.rs"]
mod tests;
