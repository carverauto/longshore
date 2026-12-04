// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What an S3 request names, read from its parsed head: its method, the
//! origin and key it is for, and the kind of call; and the signing styles
//! the cache does not serve, told apart. Nothing is copied but the key,
//! which is percent-decoded into the caller's buffer, and nothing is
//! allocated.
//!
//! The target is path-style, `/<bucket>/<key>?<query>`, or
//! virtual-hosted, `/<key>?<query>` with the bucket the first labels of
//! the `Host`. A call is told by its method, its key and its query as S3
//! tells it; a call the cache has no name for is [`Kind::Other`], as is
//! a read or write of an object that asks for more than its bytes (a
//! version, a part, an ACL, overridden response headers).

use longshore_http_client::head::{Fields, RequestHead};

mod query;
mod target;

use query::Query;

/// A request's method.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Method {
    Get,
    Head,
    Put,
    Delete,
    Post,
    /// Any other: the cache serves none.
    Other,
}

impl Method {
    /// The method named `name`, as the request line carries it: methods
    /// are case-sensitive.
    pub(crate) fn of(name: &[u8]) -> Method {
        match name {
            b"GET" => Method::Get,
            b"HEAD" => Method::Head,
            b"PUT" => Method::Put,
            b"DELETE" => Method::Delete,
            b"POST" => Method::Post,
            _ => Method::Other,
        }
    }
}

/// The kind of S3 call a request is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Kind {
    /// A GET of an object, or of one part of a multipart upload
    /// (`GetPart`, `Request::get_part`).
    GetObject,
    HeadObject,
    PutObject,
    /// A PUT with `x-amz-copy-source`.
    CopyObject,
    DeleteObject,
    /// A POST with `?uploads`.
    CreateMultipart,
    /// A PUT with `?partNumber=` and `?uploadId=`: the part's number, 1
    /// to 10,000.
    UploadPart {
        part: u16,
    },
    /// A POST with `?uploadId=`.
    CompleteMultipart,
    /// A DELETE with `?uploadId=`.
    AbortMultipart,
    /// A GET of a bucket with `?list-type=2`.
    ListV2,
    /// A POST of an object with `?x-longshore-notice` and nothing else:
    /// the client says it wrote the object at the origin, around the
    /// cache. The cache's own call, never relayed.
    Notice,
    /// Any other call: one on a bucket, or on an object's other
    /// resources (its tags, its ACL, a version, ...). Sent on to the
    /// origin as it came, and answered as the origin answered.
    Forward,
    /// No call: a connection's write when it has none.
    Other,
}

impl Kind {
    /// Whether the call is on an object, and needs a key.
    const fn of_object(self) -> bool {
        match self {
            Kind::GetObject
            | Kind::HeadObject
            | Kind::PutObject
            | Kind::CopyObject
            | Kind::DeleteObject
            | Kind::CreateMultipart
            | Kind::UploadPart { .. }
            | Kind::CompleteMultipart
            | Kind::AbortMultipart
            | Kind::Notice => true,
            Kind::ListV2 | Kind::Forward | Kind::Other => false,
        }
    }
}

/// Where some bytes lie in a request's target.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Span {
    start: u16,
    len: u16,
}

impl Span {
    /// The bytes `start..end`; the target is shorter than `u16::MAX`, as
    /// a head is.
    fn of(start: usize, end: usize) -> Span {
        Span {
            start: start as u16,
            len: (end - start) as u16,
        }
    }

    /// The bytes it names in `target`, the request's target; none if
    /// `target` is not that.
    pub(crate) fn get(self, target: &[u8]) -> &[u8] {
        let start = usize::from(self.start);
        target
            .get(start..start + usize::from(self.len))
            .unwrap_or_default()
    }
}

/// The object a request is for: its origin, and the length of its key,
/// decoded at the start of the caller's buffer. The key is empty for a
/// call on a bucket.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Target {
    pub(crate) origin: u16,
    pub(crate) key_len: usize,
}

/// What an S3 request names.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Request {
    pub(crate) method: Method,
    pub(crate) kind: Kind,
    pub(crate) target: Target,
    /// The upload's id, as the target carries it (still percent-encoded,
    /// as it is relayed): of an upload of a part, a completion and an
    /// abort, and of no other call.
    pub(crate) upload: Option<Span>,
    /// A read the cache relays whole and keeps nothing of: of a version
    /// or a part, with overrides of its answer, or with a customer's
    /// key (SSE-C).
    pub(crate) uncached: bool,
    /// The request carries a customer's key (SSE-C).
    pub(crate) customer_key: bool,
    /// A `GetPart`: a read of one part of a multipart upload, never
    /// kept, relayed by ranges of the part.
    pub(crate) get_part: bool,
}

/// Why a request names nothing the cache can act on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum RequestError {
    /// The target is not a path (`/...`).
    BadTarget,
    /// The request is presigned in its query: not served.
    Presigned,
    /// The body is `aws-chunked`: not served.
    AwsChunked,
    /// No bucket the caller knows is named, by the `Host` or the path.
    NoBucket,
    /// A call on an object names none.
    NoKey,
    /// The key does not fit the caller's buffer.
    KeyTooLong,
    /// The key has a malformed escape, or is not UTF-8 once decoded.
    BadKey,
    /// A part's number or an upload's id is malformed.
    BadArgument,
}

impl Request {
    /// What the request of `head`, parsed from `buf`, names: its origin
    /// found by `origins` from a bucket's name, and its key decoded into
    /// `key`. A presigned request and an `aws-chunked` body are told
    /// before anything of the target is looked up.
    pub(crate) fn read<F>(
        head: &RequestHead,
        buf: &[u8],
        origins: F,
        key: &mut [u8],
    ) -> Result<Request, RequestError>
    where
        F: Fn(&[u8]) -> Option<u16>,
    {
        let target = head.target(buf);
        let path_end = target
            .iter()
            .position(|b| *b == b'?')
            .unwrap_or(target.len());
        if target.first() != Some(&b'/') {
            return Err(RequestError::BadTarget);
        }
        let query = Query::scan(target, path_end);
        if query.presigned {
            return Err(RequestError::Presigned);
        }
        let fields = head.fields();
        if aws_chunked(fields, buf) {
            return Err(RequestError::AwsChunked);
        }
        let host = fields.header(buf, "host");
        let (origin, raw) =
            target::locate(&target[..path_end], host, &origins).ok_or(RequestError::NoBucket)?;
        let method = Method::of(head.method(buf));
        let copy = fields.header(buf, "x-amz-copy-source").is_some();
        let kind = classify(method, &query, target, (copy, !raw.is_empty()))?;
        let customer_key = fields
            .header(buf, "x-amz-server-side-encryption-customer-algorithm")
            .is_some();
        // A read on another's account, or that guards whose bucket it is,
        // is the origin's to weigh: it goes to the origin whole.
        let account = ["x-amz-request-payer", "x-amz-expected-bucket-owner"]
            .iter()
            .any(|name| fields.header(buf, name).is_some());
        let uncached = matches!(kind, Kind::GetObject | Kind::HeadObject)
            && (!query.plain() || customer_key || account);
        if kind.of_object() && raw.is_empty() {
            return Err(RequestError::NoKey);
        }
        let key_len = target::decode(raw, key)?;
        let upload = match kind {
            Kind::UploadPart { .. } | Kind::CompleteMultipart | Kind::AbortMultipart => {
                query.upload
            }
            Kind::GetObject
            | Kind::HeadObject
            | Kind::PutObject
            | Kind::CopyObject
            | Kind::DeleteObject
            | Kind::CreateMultipart
            | Kind::ListV2
            | Kind::Notice
            | Kind::Forward
            | Kind::Other => None,
        };
        Ok(Request {
            method,
            kind,
            target: Target { origin, key_len },
            upload,
            uncached,
            customer_key,
            get_part: kind == Kind::GetObject && query.part_read(),
        })
    }
}

/// The value of the query parameter `name` of `target`, still encoded:
/// empty if it has none, `None` if the query does not name it.
pub(crate) fn param<'a>(target: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let query = &target[target.iter().position(|b| *b == b'?')? + 1..];
    query.split(|b| *b == b'&').find_map(|pair| {
        let eq = pair.iter().position(|b| *b == b'=').unwrap_or(pair.len());
        (&pair[..eq] == name).then(|| pair.get(eq + 1..).unwrap_or_default())
    })
}

/// Percent-decode `raw`, a key or a query's value, into `out`: its
/// length. Too long for `out`, a bad escape, or not UTF-8 once decoded,
/// and it is refused, as a key is.
pub(crate) fn decode(raw: &[u8], out: &mut [u8]) -> Result<usize, RequestError> {
    target::decode(raw, out)
}

/// The kind of call of a request with `method` and `query`, whose target
/// is `target`, with `x-amz-copy-source` if `copy` and a key if `key`. A
/// plain GET, HEAD, PUT or DELETE with no key is a call on the bucket;
/// any other call on an object is named whether it has a key or not, and
/// one without is refused after.
fn classify(
    method: Method,
    q: &Query,
    target: &[u8],
    (copy, key): (bool, bool),
) -> Result<Kind, RequestError> {
    let kind = match method {
        Method::Get if !key && q.listing() => Kind::ListV2,
        Method::Get if key && (q.object_read() || q.part_read()) => Kind::GetObject,
        Method::Head if key && q.object_read() => Kind::HeadObject,
        Method::Put if q.part_upload() && !copy => Kind::UploadPart {
            part: part_number(q, target)?,
        },
        Method::Put if q.plain() && copy => Kind::CopyObject,
        Method::Put if key && q.plain() => Kind::PutObject,
        Method::Delete if q.upload_only() => Kind::AbortMultipart,
        Method::Delete if key && q.plain() => Kind::DeleteObject,
        Method::Post if q.uploads_only() => Kind::CreateMultipart,
        Method::Post if q.upload_only() => Kind::CompleteMultipart,
        Method::Post if q.notice_only() => Kind::Notice,
        Method::Get
        | Method::Head
        | Method::Put
        | Method::Delete
        | Method::Post
        | Method::Other => Kind::Forward,
    };
    let names_upload = matches!(
        kind,
        Kind::UploadPart { .. } | Kind::CompleteMultipart | Kind::AbortMultipart
    );
    if names_upload && q.upload.is_none_or(|id| id.len == 0) {
        return Err(RequestError::BadArgument);
    }
    Ok(kind)
}

/// The part number of an upload of a part: 1 to 10,000, in decimal.
fn part_number(q: &Query, target: &[u8]) -> Result<u16, RequestError> {
    let digits = q.part.map(|p| p.get(target)).unwrap_or_default();
    let n = digits.iter().try_fold(0u16, |n, d| {
        let d = d.checked_sub(b'0').filter(|d| *d < 10)?;
        n.checked_mul(10)?.checked_add(u16::from(d))
    });
    match n {
        Some(n @ 1..=10_000) if !digits.is_empty() => Ok(n),
        Some(_) | None => Err(RequestError::BadArgument),
    }
}

/// Whether the body is `aws-chunked`: said by `x-amz-content-sha256:
/// STREAMING-...`, by `Content-Encoding` listing `aws-chunked`, or by an
/// `x-amz-decoded-content-length`, which only such a body carries.
fn aws_chunked(fields: &Fields, buf: &[u8]) -> bool {
    let streaming = fields
        .headers(buf, "x-amz-content-sha256")
        .any(|v| v.len() >= 10 && v[..10].eq_ignore_ascii_case(b"STREAMING-"));
    let encoded = fields.headers(buf, "content-encoding").any(|v| {
        v.split(|b| *b == b',')
            .any(|t| t.trim_ascii().eq_ignore_ascii_case(b"aws-chunked"))
    });
    streaming || encoded || fields.header(buf, "x-amz-decoded-content-length").is_some()
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "request_notice_tests.rs"]
mod notice_tests;
