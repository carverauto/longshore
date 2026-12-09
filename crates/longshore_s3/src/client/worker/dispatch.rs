// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Turning one caller's request into the store call it asks for.

use super::super::lane::{Finished, Kind, Request, Streamed};
use super::Worker;
use longshore_common::io::{BufId, Io};
use std::sync::atomic::Ordering;

impl Worker {
    /// Note what the request is to an upload stream. True for the abort a
    /// dropped stream owes, which runs even while stopping, and which a
    /// shutdown waits for.
    fn note_stream(&mut self, r: &Request) -> bool {
        self.streamed[r.op as usize] = match r.stream {
            Streamed::Op { table, record } => Some((table, record)),
            Streamed::No | Streamed::Abort => None,
        };
        let owed = r.stream == Streamed::Abort;
        if owed {
            let _: u32 = self.lane.owed.fetch_sub(1, Ordering::AcqRel);
        }
        owed
    }

    pub(super) fn begin<IO: Io>(&mut self, io: &mut IO, r: &Request) {
        if !self.note_stream(r) && self.stopping {
            self.answer(r.op, &Finished::Closed);
            return;
        }
        if self.begin_routed(io, r) {
            return;
        }
        self.begin_origin(io, r);
    }

    /// Send `r` to the owner of its key, if the lane has a cache and the
    /// request is one it routes: whether it went.
    fn begin_routed<IO: Io>(&mut self, io: &mut IO, r: &Request) -> bool {
        let Some(route) = self.route.as_mut() else {
            return false;
        };
        let Some(to) = route.target(r) else {
            return false;
        };
        let now = io.now_ns();
        let limit = route.limit(r.budget.limit(io), now);
        let key = core::str::from_utf8(&r.key[..r.key_len as usize]).unwrap_or("");
        let buf = BufId::new(self.layout.first_buffer.get() + r.buf);
        route.s3.aim(Some(to));
        let sent = submit(&mut route.s3, io, r, (key, buf), Some(limit));
        route.s3.aim(None);
        if sent.is_err() {
            return false;
        }
        route.sent(r, now);
        self.running[r.op as usize] = true;
        true
    }

    /// The operations of the cache's store that ended: answered, or sent
    /// to the origin when the owner could not answer them.
    pub(super) fn report_route<IO: Io>(&mut self, io: &mut IO) {
        let operations = self.layout.operations;
        loop {
            let Some(route) = self.route.as_mut() else {
                return;
            };
            let Some(d) = route.s3.poll() else {
                return;
            };
            let op = d.token as u32;
            if op >= operations {
                route.told(op - operations, &d.outcome);
                continue;
            }
            match route.ended(op, &d.outcome, d.sent) {
                Some(again) => {
                    self.running[op as usize] = false;
                    self.begin_origin(io, &again);
                }
                None => {
                    self.running[op as usize] = false;
                    self.answer(op, &Finished::Outcome(d.outcome));
                }
            }
        }
    }

    /// Send `r` to the origin.
    pub(super) fn begin_origin<IO: Io>(&mut self, io: &mut IO, r: &Request) {
        let key = core::str::from_utf8(&r.key[..r.key_len as usize]).unwrap_or("");
        let buf = BufId::new(self.layout.first_buffer.get() + r.buf);
        let sent = submit(&mut self.s3, io, r, (key, buf), None);
        match sent {
            Ok(()) => self.running[r.op as usize] = true,
            Err(e) => {
                if let Some(route) = self.route.as_mut() {
                    route.origin_ended(r.op, &Finished::Rejected(e));
                }
                self.answer(r.op, &Finished::Rejected(e));
            }
        }
    }
}

/// Submit `r` on `s3`, its key `key` and its buffer `buf`; the deadline
/// of a `put`, `head` or `get` is `limit` if given, the caller's if not.
fn submit<IO: Io>(
    s3: &mut crate::s3::S3,
    io: &mut IO,
    r: &Request,
    (key, buf): (&str, BufId),
    limit: Option<crate::report::Limit>,
) -> Result<(), crate::s3::SubmitError> {
    let token = u64::from(r.op);
    let mut limit = || limit.unwrap_or_else(|| r.budget.limit(io));
    match r.kind {
        Kind::Store {
            no_clobber: false,
            checksum,
        } => s3.store(io, token, key, buf, r.len, checksum),
        Kind::Store {
            no_clobber: true,
            checksum,
        } => s3.store_no_clobber(io, token, key, buf, r.len, checksum),
        Kind::Fetch { range } => s3.fetch(io, token, key, range, buf),
        Kind::Erase => s3.erase(io, token, key),
        Kind::Copy { from_len } => match super::super::lane::copy_keys(key, from_len) {
            Some((from, to)) => s3.copy(io, token, from, to),
            None => Err(crate::s3::SubmitError::BadKey),
        },
        Kind::Begin { .. } | Kind::Part { .. } | Kind::Complete | Kind::Abort => {
            submit_multipart(s3, io, r, (key, buf))
        }
        Kind::Put { options } => {
            let limit = limit();
            s3.put(io, token, key, buf, r.len, &options, limit)
        }
        Kind::Head => {
            let limit = limit();
            s3.head(io, token, key, &r.expect, limit)
        }
        Kind::Get { range } => {
            let limit = limit();
            s3.get(io, token, key, range, &r.expect, buf, limit)
        }
        Kind::GetPart { range } => match &r.upload {
            Some(upload) => {
                let limit = limit();
                s3.get_part(io, token, key, upload, r.number, range, buf, limit)
            }
            None => Err(crate::s3::SubmitError::BadPart),
        },
        Kind::Stat { head } => s3.stat(io, token, key, head.then_some(buf)),
        Kind::List {
            delimiter,
            max_keys,
            next,
        } => super::super::query::submit_list(
            s3,
            io,
            token,
            key,
            delimiter,
            max_keys,
            next.then_some(r.len),
            buf,
        ),
        Kind::GetObjectLockConfiguration
        | Kind::PutObjectLockConfiguration
        | Kind::GetObjectRetention
        | Kind::PutObjectRetention { .. }
        | Kind::GetObjectLegalHold
        | Kind::PutObjectLegalHold
        | Kind::EraseVersion { .. } => {
            let limit = limit();
            submit_object_lock(s3, io, r, (key, buf), limit)
        }
    }
}

fn submit_multipart<IO: Io>(
    s3: &mut crate::s3::S3,
    io: &mut IO,
    r: &Request,
    (key, buf): (&str, BufId),
) -> Result<(), crate::s3::SubmitError> {
    let token = u64::from(r.op);
    match r.kind {
        Kind::Begin { checksums } => s3.multipart_begin(io, token, key, checksums),
        Kind::Part { checksum } => match &r.upload {
            Some(upload) => {
                s3.multipart_store_part(io, token, key, upload, r.number, buf, r.len, checksum)
            }
            None => Err(crate::s3::SubmitError::BadPart),
        },
        Kind::Complete => match &r.upload {
            Some(upload) => s3.multipart_complete(io, token, key, upload, buf, r.len, None),
            None => Err(crate::s3::SubmitError::BadPart),
        },
        Kind::Abort => match &r.upload {
            Some(upload) => s3.multipart_abort(io, token, key, upload),
            None => Err(crate::s3::SubmitError::BadPart),
        },
        Kind::Store { .. }
        | Kind::Fetch { .. }
        | Kind::Erase
        | Kind::Copy { .. }
        | Kind::Put { .. }
        | Kind::Head
        | Kind::Get { .. }
        | Kind::GetPart { .. }
        | Kind::Stat { .. }
        | Kind::List { .. }
        | Kind::GetObjectLockConfiguration
        | Kind::PutObjectLockConfiguration
        | Kind::GetObjectRetention
        | Kind::PutObjectRetention { .. }
        | Kind::GetObjectLegalHold
        | Kind::PutObjectLegalHold
        | Kind::EraseVersion { .. } => {
            unreachable!("submit_multipart only handles multipart kinds")
        }
    }
}

fn submit_object_lock<IO: Io>(
    s3: &mut crate::s3::S3,
    io: &mut IO,
    r: &Request,
    (key, buf): (&str, BufId),
    limit: crate::report::Limit,
) -> Result<(), crate::s3::SubmitError> {
    let token = u64::from(r.op);
    let version = r.expect.version.as_ref();
    match r.kind {
        Kind::GetObjectLockConfiguration => s3.get_object_lock_configuration(io, token, buf, limit),
        Kind::PutObjectLockConfiguration => {
            s3.put_object_lock_configuration(io, token, buf, r.len, limit)
        }
        Kind::GetObjectRetention => s3.get_object_retention(io, token, key, version, buf, limit),
        Kind::PutObjectRetention { bypass_governance } => s3.put_object_retention(
            io,
            token,
            key,
            version,
            buf,
            r.len,
            bypass_governance,
            limit,
        ),
        Kind::GetObjectLegalHold => s3.get_object_legal_hold(io, token, key, version, buf, limit),
        Kind::PutObjectLegalHold => {
            s3.put_object_legal_hold(io, token, key, version, buf, r.len, limit)
        }
        Kind::EraseVersion { bypass_governance } => {
            s3.erase_version(io, token, key, version, bypass_governance, limit)
        }
        Kind::Store { .. }
        | Kind::Fetch { .. }
        | Kind::Erase
        | Kind::Copy { .. }
        | Kind::Begin { .. }
        | Kind::Part { .. }
        | Kind::Complete
        | Kind::Abort
        | Kind::Put { .. }
        | Kind::Head
        | Kind::Get { .. }
        | Kind::GetPart { .. }
        | Kind::Stat { .. }
        | Kind::List { .. } => unreachable!("submit_object_lock only handles Object Lock kinds"),
    }
}
