// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `put`, `head` and `get` through the shared client: one request, or a
//! few, within a deadline, and a report of exactly what happened.

use super::lane::{Finished, Kind};
use super::{error_of, least_busy, Buffer, Client, Error, Pending};
use crate::multipart::UploadId;
use crate::report::{Expect, Limit, Put, Report};
use crate::s3::Outcome;
use longshore_common::io::Io;
use std::time::Instant;

/// How far one `put`, `head` or `get` may go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    pub(crate) attempts: u32,
    pub(crate) deadline: Option<Instant>,
}

impl Budget {
    /// At most `attempts` requests, none started at or after `deadline`.
    #[inline]
    pub const fn new(attempts: u32, deadline: Option<Instant>) -> Self {
        Budget { attempts, deadline }
    }

    /// As many attempts as the client makes for its other operations, and
    /// no deadline.
    pub const UNLIMITED: Budget = Budget {
        attempts: u32::MAX,
        deadline: None,
    };

    /// One request, started before `deadline` or not at all.
    pub const fn once(deadline: Instant) -> Budget {
        Budget {
            attempts: 1,
            deadline: Some(deadline),
        }
    }

    /// This budget on the clock of the I/O thread that carries it out.
    pub(super) fn limit<IO: Io>(&self, io: &mut IO) -> Limit {
        Limit {
            attempts: self.attempts,
            deadline_ns: self.deadline.map(|deadline| {
                let left = deadline.saturating_duration_since(Instant::now());
                io.now_ns()
                    .saturating_add(left.as_nanos().min(u128::from(u64::MAX)) as u64)
            }),
        }
    }
}

/// The report of an operation that ends with one. Anything else means
/// nothing was sent.
pub(super) fn report_of(finished: &Finished, _: u32) -> Result<Report, Error> {
    match finished {
        Finished::Outcome(Outcome::Report(report)) => Ok(*report),
        other @ (Finished::Outcome(_) | Finished::Rejected(_) | Finished::Closed) => {
            Err(error_of(other))
        }
    }
}

impl Client {
    /// Store the first `len` bytes of `body` under `key` as `options` say,
    /// within `budget`, and report what the store answered.
    ///
    /// The result is `Err` only when nothing was sent: the key or length
    /// was refused, or the client was shut down. Otherwise it is a
    /// [`Report`], whatever the store's status. It comes, with the buffer,
    /// only once the I/O thread has finished with the operation and the
    /// kernel with the buffer, so the result is also the sign that nothing
    /// of the operation is still in progress. One exception: an I/O thread
    /// whose ring failed and could not be stopped gives the buffer back
    /// void, as [`Buffer`] describes.
    ///
    /// Nothing is decided for the caller. A store that refuses because an
    /// object exists answers 412, and with more than one attempt
    /// [`Report::unanswered`] tells whether an earlier request of this same
    /// call may be what wrote it.
    pub fn put(
        &self,
        key: &str,
        body: Buffer,
        len: usize,
        options: &Put,
        budget: Budget,
    ) -> Pending<(Result<Report, Error>, Buffer)> {
        let too_long = len > body.lane.buf_size;
        let (lane, buf, alive) = body.into_parts();
        let kind = Kind::Put { options: *options };
        let early = too_long.then_some(Error::TooLong);
        Pending::new(
            (lane, alive),
            key,
            kind,
            Some(buf),
            len as u32,
            early,
            report_of,
        )
        .within(budget, &Expect::default())
    }

    /// Ask the store about the object `expect` names under `key`, within
    /// `budget`, without fetching it. The result is as for [`Client::put`].
    /// No object is an answer with status 404, and an object other than
    /// the one expected is an answer with status 412.
    pub fn head(
        &self,
        key: &str,
        expect: &Expect,
        budget: Budget,
    ) -> Pending<Result<Report, Error>> {
        let first = self.lanes[least_busy(&self.lanes)].clone();
        let pending = Pending::new(
            (first, self.alive.clone()),
            key,
            Kind::Head,
            None,
            0,
            None,
            report_of,
        )
        .within(budget, expect);
        if self.lanes.len() > 1 {
            pending.on_any(self.lanes.clone())
        } else {
            pending
        }
    }

    /// Fetch the object `expect` names under `key`, or bytes `first..=last`
    /// of it, into `into`, within `budget`. The result is as for
    /// [`Client::put`]. The bytes are in the buffer, as many as the
    /// answer's `body_len`, and they are the object's only when its status
    /// is 200 or 206. Compare the answer's range with the one asked for: a
    /// store may serve less, and one that ignores ranges answers 200.
    pub fn get(
        &self,
        key: &str,
        range: Option<(u64, u64)>,
        expect: &Expect,
        into: Buffer,
        budget: Budget,
    ) -> Pending<(Result<Report, Error>, Buffer)> {
        let (lane, buf, alive) = into.into_parts();
        let kind = Kind::Get { range };
        Pending::new((lane, alive), key, kind, Some(buf), 0, None, report_of).within(budget, expect)
    }

    /// Read part `number` of the multipart upload `upload` of `key`, or
    /// bytes `first..=last` of that part, into `into`, within `budget`, as
    /// [`S3::get_part`](crate::s3::S3::get_part) does; the result is as
    /// for [`Client::get`]. The answer carries the upload's state, and an
    /// answer without one was not answered as a `GetPart`: its bytes are
    /// not the part. A client that reads through a cache sends this to the
    /// origin, as it does the parts of an upload: a part of an upload in
    /// progress can change, and the cache keeps none.
    ///
    /// A refusal's error document is in the buffer, `body_len` bytes of
    /// it: `NoSuchPart` for a part not stored (yet), `NoSuchUpload` for an
    /// upload aborted or never begun. A writer hands a reader the upload id
    /// ([`Client::upload_begin`], or [`super::Upload::upload_id`] once a
    /// stream has begun), and the reader asks for part 1, 2, … in turn; the
    /// store's `get_part` says what each refusal tells it.
    pub fn get_part(
        &self,
        key: &str,
        upload: &UploadId,
        number: u32,
        range: Option<(u64, u64)>,
        into: Buffer,
        budget: Budget,
    ) -> Pending<(Result<Report, Error>, Buffer)> {
        let (lane, buf, alive) = into.into_parts();
        let kind = Kind::GetPart { range };
        Pending::new((lane, alive), key, kind, Some(buf), 0, None, report_of)
            .of_upload(upload, number)
            .within(budget, &Expect::default())
    }
}

impl Budget {
    /// Requests the operation may send, counting the first. Zero is read
    /// as one, and more than the client's own limit ([`super::Builder::attempts_max`],
    /// four by default) as that limit. With one, a request is signed once
    /// and sent at most once.
    #[inline]
    pub const fn attempts(self) -> u32 {
        self.attempts
    }

    /// No request is started at or after this instant, and one in progress
    /// is cancelled at the I/O thread's next timer turn, which comes every
    /// 50 ms. The operation ends when the kernel has let go of the request,
    /// so it ends shortly after the deadline, not at it. The time a call
    /// spends waiting for a buffer or an operation slot is not bounded by
    /// this: a request that reaches the I/O thread after the deadline is
    /// simply not sent.
    #[inline]
    pub const fn deadline(self) -> Option<Instant> {
        self.deadline
    }
}
