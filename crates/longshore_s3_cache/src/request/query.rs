// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A target's query, read for what tells S3's calls apart. Names are
//! compared as S3 compares them, case and all; the names of a presigned
//! request are compared without case, as refusing more of them is safe.

use super::Span;

/// The parameters of a ListObjectsV2 besides `list-type`.
const LISTING: [&[u8]; 8] = [
    b"prefix",
    b"delimiter",
    b"continuation-token",
    b"max-keys",
    b"start-after",
    b"fetch-owner",
    b"encoding-type",
    b"optional-object-attributes",
];

/// The parameter of a client's notice that it wrote an object at the
/// origin, around the cache: `POST /<bucket>/<key>?x-longshore-notice`.
pub(crate) const NOTICE: &[u8] = b"x-longshore-notice";

/// What a query says of the call.
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Query {
    /// `X-Amz-Signature` or `X-Amz-Credential`: the request is presigned.
    pub(super) presigned: bool,
    /// `list-type=2`.
    list_v2: bool,
    /// `uploads`.
    uploads: bool,
    /// `uploadId=`, its value.
    pub(super) upload: Option<Span>,
    /// `partNumber=`, its value.
    pub(super) part: Option<Span>,
    /// `part`, with no value: a `GetPart` reads a part of an upload.
    get_part: bool,
    /// [`NOTICE`]: a client says it wrote the object at the origin.
    notice: bool,
    /// One of the parameters of a listing other than `list-type`.
    listing_args: bool,
    /// `versionId=` or a `response-*` override: a read of the object, but
    /// not one the cache serves from its tiers.
    reading: bool,
    /// Any other parameter, or one of those above twice. `x-id`, which
    /// AWS's SDKs add to name the call, is ignored.
    other: bool,
}

impl Query {
    /// The query of `target`, whose path ends at `path_end` (at its `?`,
    /// or at its end if it has no query).
    pub(super) fn scan(target: &[u8], path_end: usize) -> Query {
        let mut q = Query::default();
        let mut at = path_end + 1;
        while at < target.len() {
            let end = target[at..]
                .iter()
                .position(|b| *b == b'&')
                .map_or(target.len(), |n| at + n);
            q.note(target, at, end);
            at = end + 1;
        }
        q
    }

    /// Note the parameter at `target[at..end]`.
    fn note(&mut self, target: &[u8], at: usize, end: usize) {
        let param = &target[at..end];
        let eq = param.iter().position(|b| *b == b'=');
        let name = &param[..eq.unwrap_or(param.len())];
        let value = Span::of(eq.map_or(end, |eq| at + eq + 1), end);
        let twice = match name {
            b"" | b"x-id" => false,
            b"list-type" if value.get(target) == b"2" => {
                core::mem::replace(&mut self.list_v2, true)
            }
            b"uploads" => core::mem::replace(&mut self.uploads, true),
            b"part" if value.get(target).is_empty() => core::mem::replace(&mut self.get_part, true),
            NOTICE => core::mem::replace(&mut self.notice, true),
            b"uploadId" => self.upload.replace(value).is_some(),
            b"partNumber" => self.part.replace(value).is_some(),
            _ if name == b"versionId" || name.starts_with(b"response-") => {
                self.reading = true;
                false
            }
            _ if LISTING.contains(&name) => {
                self.listing_args = true;
                false
            }
            _ => {
                self.presigned |= name.eq_ignore_ascii_case(b"X-Amz-Signature")
                    || name.eq_ignore_ascii_case(b"X-Amz-Credential");
                true
            }
        };
        self.other |= twice;
    }

    /// Nothing but `x-id`: a plain call on an object or a bucket.
    pub(super) fn plain(&self) -> bool {
        !self.get_part
            && !self.reading
            && !self.list_v2
            && !self.uploads
            && self.upload.is_none()
            && self.part.is_none()
            && !self.listing_args
            && !self.notice
            && !self.other
    }

    /// `list-type=2` and a listing's parameters.
    /// A read of an object the cache relays whole: by its version, by a
    /// part's number, or with overrides of what its answer says.
    pub(super) fn object_read(&self) -> bool {
        !self.get_part
            && !self.list_v2
            && !self.uploads
            && self.upload.is_none()
            && !self.listing_args
            && !self.notice
            && !self.other
    }

    pub(super) fn listing(&self) -> bool {
        !self.get_part
            && !self.reading
            && self.list_v2
            && !self.uploads
            && self.upload.is_none()
            && self.part.is_none()
            && !self.notice
            && !self.other
    }

    /// [`NOTICE`], and nothing else.
    pub(super) fn notice_only(&self) -> bool {
        !self.get_part
            && !self.reading
            && self.notice
            && !self.list_v2
            && !self.uploads
            && self.upload.is_none()
            && self.part.is_none()
            && !self.listing_args
            && !self.other
    }

    /// `uploadId` and `partNumber`, and nothing else.
    pub(super) fn part_upload(&self) -> bool {
        !self.get_part
            && !self.reading
            && self.upload.is_some()
            && self.part.is_some()
            && !self.uploads
            && !self.list_v2
            && !self.listing_args
            && !self.notice
            && !self.other
    }

    /// `uploadId`, and nothing else.
    pub(super) fn upload_only(&self) -> bool {
        !self.get_part
            && !self.reading
            && self.upload.is_some()
            && self.part.is_none()
            && !self.uploads
            && !self.list_v2
            && !self.listing_args
            && !self.notice
            && !self.other
    }

    /// `part`, `partNumber` and `uploadId`, and nothing else but what
    /// a read may carry: a `GetPart`.
    pub(super) fn part_read(&self) -> bool {
        self.get_part
            && self.upload.is_some()
            && self.part.is_some()
            && !self.uploads
            && !self.list_v2
            && !self.listing_args
            && !self.notice
            && !self.other
    }

    /// `uploads`, and nothing else.
    pub(super) fn uploads_only(&self) -> bool {
        !self.get_part
            && !self.reading
            && self.uploads
            && self.upload.is_none()
            && self.part.is_none()
            && !self.list_v2
            && !self.listing_args
            && !self.notice
            && !self.other
    }
}
