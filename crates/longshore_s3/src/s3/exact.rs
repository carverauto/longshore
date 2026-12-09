// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `put`, `head` and `get`: operations that report what the store answered
//! instead of deciding what it means, within a limit of attempts and time.
//! Their forms that also send a caller's headers are in `exact_with`.

use super::consts::NO_OPTIONS;
use super::*;
use crate::multipart::Fixed;
use crate::object_lock::{LegalHold, ObjectLock, ObjectLockMode};
use crate::report::{
    base64_decode, Answer, ContentRange, ETag, End, Expect, Limit, Put, ServerEncryption, Signed,
    UploadStatus, VersionId, SIGNED_HEADERS_MAX,
};
pub(super) use crate::report::{Cause, Encryption};
use crate::time::parse_iso8601_utc;

/// What such an operation asked for, and how far it has got.
#[derive(Clone, Copy, Default, Hash)]
pub(super) struct Exact {
    attempts_max: u32,
    deadline: Option<u64>,
    /// The deadline passed while a request was in progress, and the
    /// request has been asked to stop.
    expired: bool,
    pub(super) if_match: Option<ETag>,
    pub(super) encryption: Option<Encryption>,
    pub(super) object_lock: ObjectLock,
    /// The request of the attempt in progress.
    pub(super) signing: Option<Signed>,
    /// The last request handed to the `Io` for sending.
    request: Option<Signed>,
    sent: u32,
    unanswered: u32,
    /// The store's answer to the last request sent, if it gave one.
    answer: Option<Answer>,
}

/// The evidence of a request as it was signed. Names that do not fit in
/// the report are left off whole, and it says so.
#[expect(
    clippy::expect_used,
    reason = "called only for a request that was just signed, so it is within every signing limit"
)]
pub(super) fn describe(method: &'static str, date: &[u8; 16], req: &sigv4::Request) -> Signed {
    let mut names = [0u8; super::consts::SIGNED_NAMES_MAX];
    let n = sigv4::signed_headers(req, &mut names)
        .expect("SIGNED_NAMES_MAX holds the names of every header a request signs");
    let complete = n <= SIGNED_HEADERS_MAX;
    let kept = if complete {
        n
    } else {
        names[..=SIGNED_HEADERS_MAX]
            .iter()
            .rposition(|b| *b == b';')
            .unwrap_or(0)
    };
    Signed {
        method,
        date: *date,
        canonical_request_sha256: sigv4::canonical_request_sha256(req)
            .expect("the request was signed, so it is within the limits"),
        signed_headers: Fixed::new(&names[..kept])
            .expect("a request signs its host at least, and a name is shorter than the room"),
        signed_headers_complete: complete,
    }
}

impl S3 {
    /// Store `len` bytes of `body` at `key` as `options` say, within
    /// `limit`. The outcome is always [`Outcome::Report`].
    ///
    /// Nothing is decided here: a refusal because the object exists is a
    /// report whose answer has status 412, and the comparison that
    /// [`S3::store_no_clobber`] makes after a refused retry is not made.
    /// [`S3::put_with`] also sends a caller's headers.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn put<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        body: BufId,
        len: u32,
        options: &Put,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        self.put_with(io, token, key, body, len, options, &NO_OPTIONS, limit)
    }

    /// Ask the store about `key` without fetching it, within `limit`. The
    /// outcome is always [`Outcome::Report`]: an object that is not there
    /// is an answer with status 404, and one that is not the object
    /// `expect` names is an answer with status 412.
    pub fn head<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        expect: &Expect,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        self.head_with(io, token, key, expect, &NO_OPTIONS, limit)
    }

    /// Fetch the object `expect` names, or the inclusive byte `range` of
    /// it, into `into`, within `limit`. The outcome is always
    /// [`Outcome::Report`]. A ranged fetch that the store answers with the
    /// whole object is an answer with status 200, and the range a store
    /// did serve is in the answer for the caller to compare.
    #[expect(
        clippy::too_many_arguments,
        reason = "every `S3` request method takes the `Io`, the caller's token and the key, then this request's own parts as plain arguments, with no options struct to build per call"
    )]
    pub fn get<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        range: Option<(u64, u64)>,
        expect: &Expect,
        into: BufId,
        limit: Limit,
    ) -> Result<(), SubmitError> {
        self.get_with(io, token, key, range, expect, into, &NO_OPTIONS, limit)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the one path behind `put`, `head` and `get`, which pass their request's parts through to it unchanged"
    )]
    pub(super) fn submit_exact<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        key: &str,
        kind: Kind,
        body: Option<(BufId, u32)>,
        response_buf: Option<BufId>,
        checksum: Checksum,
        query: &[u8],
        mut asked: Exact,
        limit: Limit,
        options: &Options,
        to: Option<(SocketAddr, u16)>,
    ) -> Result<(), SubmitError> {
        if self.cfg.vendor != Vendor::S3 {
            return Err(SubmitError::Unsupported);
        }
        self.check_headers(options)?;
        // A header value is visible ASCII; anything else could not be sent
        // as it was given.
        let visible = |tag: &ETag| tag.as_bytes().iter().all(|b| (b' '..=b'~').contains(b));
        if !asked.if_match.as_ref().is_none_or(visible) {
            return Err(SubmitError::BadKey);
        }
        let i = self.prepare(
            io,
            token,
            key,
            kind,
            body,
            response_buf,
            checksum,
            query,
            to,
        )?;
        self.give_options(i, options);
        asked.set_limit(limit, self.slots[i].attempts_max);
        self.slots[i].exact = Some(asked);
        self.attempt(io, i);
        Ok(())
    }

    /// Whether the request in progress or last sent under `token` was
    /// handed to the `Io` for sending, for an owner that must end the
    /// operation itself because the `Io` has failed.
    pub fn abandoned(&self, token: u64) -> Option<Report> {
        let (i, s) = self.slots[..self.cfg.requests_max as usize]
            .iter()
            .enumerate()
            .find(|(_, s)| {
                s.token == token && matches!(s.state, State::InFlight | State::Waiting { .. })
            })?;
        let mut exact = s.exact?;
        if s.state == State::InFlight && self.client.sent(i as u64) {
            exact.sent += 1;
            exact.unanswered += 1;
            exact.request = exact.signing;
            exact.answer = None;
        }
        Some(exact.report(Cause::Closed))
    }

    pub(super) fn past_deadline<IO: Io>(&self, io: &mut IO, i: usize) -> bool {
        self.slots[i]
            .exact
            .and_then(|exact| exact.deadline)
            .is_some_and(|deadline| io.now_ns() >= deadline)
    }

    /// End slot `i` with no answer to its last attempt.
    pub(super) fn end_unanswered(&mut self, i: usize, cause: Cause) {
        #[expect(clippy::expect_used, reason = "only exact operations end unanswered")]
        let exact = self.slots[i].exact.expect("only such operations end so");
        self.finish(i, &Outcome::Report(exact.report(cause)));
    }

    /// End slot `i` because its attempt could not begin.
    pub(super) fn fail_unsent(&mut self, i: usize, fatal: Fatal) {
        if self.slots[i].exact.is_none() {
            return self.finish(i, &Outcome::Fatal(fatal));
        }
        self.end_unanswered(
            i,
            match fatal {
                Fatal::Transport(e) => Cause::Transport(e),
                Fatal::Status(_)
                | Fatal::RetriesExhausted
                | Fatal::ChecksumMismatch
                | Fatal::NoAddress
                | Fatal::RangeIgnored
                | Fatal::BadResponse
                | Fatal::ErrorDocument => Cause::NoAddress,
            },
        );
    }

    /// End operations whose deadline has passed: at once if nothing of
    /// theirs is in progress, otherwise once their request has stopped.
    pub(super) fn expire<IO: Io>(&mut self, io: &mut IO, now: u64) {
        for i in 0..self.cfg.requests_max as usize {
            let s = self.slots[i];
            let Some(exact) = s.exact else { continue };
            if exact.expired || !exact.deadline.is_some_and(|deadline| now >= deadline) {
                continue;
            }
            match s.state {
                State::Waiting { .. } => self.end_unanswered(i, Cause::Deadline),
                State::InFlight => {
                    self.slots[i].exact = Some(Exact {
                        expired: true,
                        ..exact
                    });
                    if let Handled::Done(d) = self.client.cancel(io, i as u64) {
                        self.on_attempt_done(io, i, d.result(), d.sent());
                    }
                }
                State::Free | State::Finished => {}
            }
        }
    }

    pub(super) fn on_exact_done<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        result: Result<client::Response, Error>,
        sent: bool,
    ) {
        let s = self.slots[i];
        #[expect(
            clippy::expect_used,
            reason = "on_done calls this only when exact is set"
        )]
        let mut exact = s.exact.expect("called for such operations only");
        if sent {
            exact.sent += 1;
            exact.request = exact.signing;
        }
        exact.signing = None;
        let answer = result.ok().map(|r| self.answer_of(io, &s, r));
        if sent {
            exact.unanswered += u32::from(answer.is_none());
            exact.answer = answer;
        }
        let mut class = classify(&result);
        // Bytes that do not match the store's checksum were damaged on the
        // way, and fetching again may bring the right ones.
        if answer.is_some_and(|a| a.verified == Some(false)) {
            class = Class::Retry;
        }
        self.slots[i].exact = Some(exact);
        let again = !exact.expired && s.attempts < exact.attempts_max && !self.past_deadline(io, i);
        match class {
            Class::Retry if again => return self.attempt(io, i),
            Class::RetryDelayed if again => {
                let delay = self.cfg.backoff_after(s.delays);
                self.slots[i].delays += 1;
                return self.wait(io, i, delay);
            }
            Class::Success | Class::Retry | Class::RetryDelayed | Class::Fatal => {}
        }
        let cause = match result {
            // A request stopped for the deadline ends as a timeout.
            Err(Error::Timeout) if exact.expired => Cause::Deadline,
            Err(e) => Cause::Transport(e),
            // Not used: an answer is what the operation ends with.
            Ok(_) => Cause::Closed,
        };
        self.finish(i, &Outcome::Report(exact.report(cause)));
    }

    /// What the response on `r.conn` said, for the operation in slot `s`.
    fn answer_of<IO: Io>(&self, io: &mut IO, s: &Slot, r: client::Response) -> Answer {
        let mut malformed = false;
        let conn = r.conn();
        // A header that is there but does not fit or parse is reported as
        // such, not as absent.
        let etag = present(self.client.header(io, conn, "etag"), &mut malformed).map(Fixed::new);
        let version = present(
            self.client.header(io, conn, "x-amz-version-id"),
            &mut malformed,
        )
        .map(Fixed::new);
        let request_id = present(
            self.client.header(io, conn, "x-amz-request-id"),
            &mut malformed,
        )
        .map(Fixed::new);
        let content_range = present(
            self.client.header(io, conn, "content-range"),
            &mut malformed,
        )
        .map(ContentRange::parse);
        let encryption = present(
            self.client.header(io, conn, "x-amz-server-side-encryption"),
            &mut malformed,
        )
        .map(|v| match v {
            b"AES256" => ServerEncryption::Aes256,
            _ => ServerEncryption::Other,
        });
        let (sha256, crc64, upload_status) = self.integrity_headers_of(io, conn, &mut malformed);
        let (object_lock_mode, object_lock_retain_until, object_lock_legal_hold) =
            self.lock_headers_of(io, conn, &mut malformed);
        malformed |= etag == Some(None)
            || version == Some(None)
            || request_id == Some(None)
            || content_range == Some(None);
        let mut answer = Answer {
            status: r.status(),
            etag: etag.flatten(),
            version: version.flatten(),
            request_id: request_id.flatten(),
            content_length: self.client.content_length(conn),
            content_range: content_range.flatten(),
            encryption,
            sha256,
            crc64,
            upload_status,
            object_lock_mode,
            object_lock_retain_until,
            object_lock_legal_hold,
            body_len: s.response_buf.map_or(0, |_| r.body_len()),
            verified: None,
            malformed,
        };
        answer.verified = verified(io, s, &r, answer.crc64);
        answer
    }

    fn integrity_headers_of<IO: Io>(
        &self,
        io: &mut IO,
        conn: u32,
        malformed: &mut bool,
    ) -> (Option<[u8; 32]>, Option<[u8; 12]>, Option<UploadStatus>) {
        let sha256 = present(
            self.client.header(io, conn, "x-amz-checksum-sha256"),
            malformed,
        )
        .map(base64_decode);
        let crc64 = present(self.client.header(io, conn, CHECKSUM_HEADER), malformed)
            .map(|v| <[u8; 12]>::try_from(v).ok());
        let upload_status = present(
            self.client
                .header(io, conn, "x-amz-multipart-upload-status"),
            malformed,
        )
        .map(upload_status);
        *malformed |= sha256 == Some(None) || crc64 == Some(None) || upload_status == Some(None);
        (sha256.flatten(), crc64.flatten(), upload_status.flatten())
    }

    fn lock_headers_of<IO: Io>(
        &self,
        io: &mut IO,
        conn: u32,
        malformed: &mut bool,
    ) -> (Option<ObjectLockMode>, Option<u64>, Option<LegalHold>) {
        let mode = present(
            self.client.header(io, conn, "x-amz-object-lock-mode"),
            malformed,
        )
        .map(ObjectLockMode::parse);
        let retain_until = present(
            self.client
                .header(io, conn, "x-amz-object-lock-retain-until-date"),
            malformed,
        )
        .map(parse_iso8601_utc);
        let legal_hold = present(
            self.client.header(io, conn, "x-amz-object-lock-legal-hold"),
            malformed,
        )
        .map(LegalHold::parse);
        *malformed |= mode == Some(None) || retain_until == Some(None) || legal_hold == Some(None);
        (mode.flatten(), retain_until.flatten(), legal_hold.flatten())
    }
}

/// For a whole fetch answered 200 with a CRC-64/NVME, `theirs`: whether
/// the bytes received match it.
fn verified<IO: Io>(
    io: &mut IO,
    s: &Slot,
    r: &client::Response,
    theirs: Option<[u8; 12]>,
) -> Option<bool> {
    let (Kind::Fetch { range: None }, 200, Some(theirs), Some(buf)) =
        (s.kind, r.status(), theirs, s.response_buf)
    else {
        return None;
    };
    let body = &io.buf(buf)[..r.body_len() as usize];
    let ours = longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(body));
    Some(ours == theirs)
}

/// `x-amz-multipart-upload-status`, if it is a value S3 gives.
fn upload_status(value: &[u8]) -> Option<UploadStatus> {
    match value {
        b"IN_PROGRESS" => Some(UploadStatus::InProgress),
        b"COMPLETED" => Some(UploadStatus::Completed),
        _ => None,
    }
}

/// `versionId=` and `version` encoded, written into `out`; nothing without
/// a version. How long it is.
pub(super) fn version_query(version: Option<&VersionId>, out: &mut [u8; QUERY_MAX]) -> usize {
    let Some(version) = version else {
        return 0;
    };
    let name = b"versionId=";
    out[..name.len()].copy_from_slice(name);
    #[expect(
        clippy::expect_used,
        reason = "QUERY_MAX is sized for VERSION_ID_MAX bytes encoded, the most a VersionId holds"
    )]
    let encoded = uri_encode(version.as_bytes(), true, &mut out[name.len()..])
        .expect("QUERY_MAX holds any version id encoded");
    name.len() + encoded
}

/// A header's value if it has one. A header sent with nothing in it is
/// noted as malformed and read as absent.
fn present<'a>(value: Option<&'a [u8]>, malformed: &mut bool) -> Option<&'a [u8]> {
    *malformed |= value.is_some_and(|v| v.is_empty());
    value.filter(|v| !v.is_empty())
}

impl Exact {
    /// An operation that asks for the object `if_match` names, if any,
    /// and for `encryption`, if any.
    pub(super) fn asking(if_match: Option<&ETag>, encryption: Option<Encryption>) -> Exact {
        Exact {
            if_match: if_match.copied(),
            encryption,
            ..Exact::default()
        }
    }

    pub(super) fn with_object_lock(mut self, object_lock: ObjectLock) -> Self {
        self.object_lock = object_lock;
        self
    }

    /// Within `limit`, of at most `most` attempts.
    pub(super) fn set_limit(&mut self, limit: Limit, most: u32) {
        self.attempts_max = limit.attempts.clamp(1, most);
        self.deadline = limit.deadline_ns;
    }

    /// How the operation ended. The last request sent decides: its answer
    /// if it got one, otherwise `cause`, which is also why nothing was sent
    /// if nothing was.
    fn report(&self, cause: Cause) -> Report {
        let end = match (self.sent, self.answer) {
            (0, _) => End::NotSent(cause),
            (_, Some(answer)) => End::Answered(answer),
            (_, None) => End::Unknown(cause),
        };
        Report {
            end,
            request: self.request,
            sent: self.sent,
            unanswered: self.unanswered,
        }
    }
}
