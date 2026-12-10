// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The error documents S3 answers with, as S3 writes them.

use super::*;

/// What an S3 error document says.
pub(super) struct S3Error {
    pub(super) status: u16,
    pub(super) reason: &'static str,
    pub(super) code: &'static str,
    pub(super) message: &'static str,
}

pub(super) const NO_SUCH_KEY: S3Error = S3Error {
    status: 404,
    reason: "Not Found",
    code: "NoSuchKey",
    message: "The specified key does not exist.",
};

pub(super) const PRECONDITION_FAILED: S3Error = S3Error {
    status: 412,
    reason: "Precondition Failed",
    code: "PreconditionFailed",
    message: "At least one of the pre-conditions you specified did not hold",
};

pub(super) const INVALID_RANGE: S3Error = S3Error {
    status: 416,
    reason: "Requested Range Not Satisfiable",
    code: "InvalidRange",
    message: "The requested range is not satisfiable",
};

pub(super) const ACCESS_DENIED: S3Error = S3Error {
    status: 403,
    reason: "Forbidden",
    code: "AccessDenied",
    message: "Access Denied",
};

pub(super) const NO_SUCH_VERSION: S3Error = S3Error {
    status: 404,
    reason: "Not Found",
    code: "NoSuchVersion",
    message: "The specified version does not exist.",
};

pub(super) const MISSING_OBJECT_LOCK_CONFIG: S3Error = S3Error {
    status: 404,
    reason: "Not Found",
    code: "ObjectLockConfigurationNotFoundError",
    message: "Object Lock configuration does not exist for this bucket",
};

/// What S3 answers `GET ?retention` or `GET ?legal-hold` with on a
/// version that has neither: `NoSuchObjectLockConfiguration`, not the
/// bucket-level `ObjectLockConfigurationNotFoundError`.
pub(super) const MISSING_OBJECT_LOCK_STATE: S3Error = S3Error {
    status: 404,
    reason: "Not Found",
    code: "NoSuchObjectLockConfiguration",
    message: "The specified object does not have an Object Lock configuration",
};

pub(super) const METHOD_NOT_ALLOWED: S3Error = S3Error {
    status: 405,
    reason: "Method Not Allowed",
    code: "MethodNotAllowed",
    message: "The specified method is not allowed against this resource.",
};

pub(super) const INVALID_BUCKET_STATE: S3Error = S3Error {
    status: 400,
    reason: "Bad Request",
    code: "InvalidBucketState",
    message: "Versioning must be 'Enabled' on the bucket to apply a Object Lock configuration",
};

pub(super) const MALFORMED_XML: S3Error = S3Error {
    status: 400,
    reason: "Bad Request",
    code: "MalformedXML",
    message:
        "The XML you provided was not well-formed or did not validate against our published schema",
};

/// A request S3 cannot carry out as asked; `message` says why.
pub(super) const fn invalid_request(message: &'static str) -> S3Error {
    S3Error {
        status: 400,
        reason: "Bad Request",
        code: "InvalidRequest",
        message,
    }
}

/// A request with a value S3 does not accept; `message` says which.
pub(super) const fn invalid_argument(message: &'static str) -> S3Error {
    S3Error {
        status: 400,
        reason: "Bad Request",
        code: "InvalidArgument",
        message,
    }
}

impl Server {
    /// Answer with the error document `e`, or for a HEAD its status alone.
    pub(super) fn s3_error<IO: Io>(&mut self, io: &mut IO, i: usize, e: &S3Error) {
        self.s3_error_naming(io, i, e, None);
    }

    /// As [`Server::s3_error`], naming `key` in the document.
    pub(super) fn s3_error_naming<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        e: &S3Error,
        key: Option<&[u8]>,
    ) {
        let c = &self.conns[i];
        if &c.method[..c.method_len] == b"HEAD" {
            return self.status(io, i, e.status, e.reason, 0, 0, false);
        }
        let body = io.buf(self.body_buf(i));
        let mut n = 0;
        let mut put = |bytes: &[u8]| {
            body[n..n + bytes.len()].copy_from_slice(bytes);
            n += bytes.len();
        };
        put(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>");
        put(e.code.as_bytes());
        put(b"</Code><Message>");
        put(e.message.as_bytes());
        put(b"</Message>");
        if let Some(key) = key {
            put(b"<Key>");
            for b in key {
                match b {
                    b'&' => put(b"&amp;"),
                    b'<' => put(b"&lt;"),
                    b'>' => put(b"&gt;"),
                    b'"' => put(b"&quot;"),
                    b'\'' => put(b"&apos;"),
                    _ => put(&[*b]),
                }
            }
            put(b"</Key>");
        }
        put(b"</Error>");
        self.conns[i].reply_xml = true;
        self.status(io, i, e.status, e.reason, n as u64, n as u32, false);
    }

    /// Answer that the key the request names does not exist: S3's
    /// `NoSuchKey` document, naming the key.
    pub(super) fn no_such_key<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let c = &self.conns[i];
        let path = &c.target[..c.target_len];
        // A target that is not an object query keeps its query.
        let path = &path[..path.iter().position(|b| *b == b'?').unwrap_or(path.len())];
        let mut key = [0u8; TARGET_MAX];
        let n = percent_decode(path.get(1..).unwrap_or(&[]), &mut key);
        self.s3_error_naming(io, i, &NO_SUCH_KEY, Some(&key[..n]));
    }
}
