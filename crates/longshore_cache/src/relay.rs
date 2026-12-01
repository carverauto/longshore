// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A call sent on to the origin through its store, with the cache's own
//! credentials and every end-to-end header of its client's, once: its
//! client decides whether to try again. The body goes from the chunk it
//! was received into. What the call names besides its key (an upload's
//! id) is read again from its head, which stays in the connection's
//! buffer until the call is answered, into room on the stack.
//!
//! A write whose body the cache keeps, and the steps of an upload, go
//! through the store's own calls for them. Every other call, a copy and
//! a listing among them, is sent on whole (`S3::forward`): its method,
//! its query as the client wrote it, its headers and its body, the
//! answer landing in a chunk of its own. A listing whose document is
//! more than a block is not held, and is answered 503.

use crate::cache::Cache;
use crate::carry;
use crate::conn::State;
use crate::refusal::Refusal;
use crate::request::{self, Kind};
use longshore_common::io::Io;
use longshore_http_client::head::parse_request;
use longshore_s3::multipart::{UploadId, UPLOAD_ID_MAX};
use longshore_s3::options::Options;
use longshore_s3::report::{Limit, Put};
use longshore_s3::s3::{Checksum, Forward, Method, SubmitError};
use longshore_s3::sigv4::verify::QUERY_TEXT_MAX;

/// The tokens of the calls relayed, one a connection from here: far
/// above the fills'.
pub(crate) const RELAYED: u64 = 1 << 62;

/// What a submission refused is answered with.
const fn refused(why: SubmitError) -> Refusal {
    match why {
        SubmitError::Busy => Refusal::Busy,
        SubmitError::BadKey
        | SubmitError::BadRange
        | SubmitError::BadPart
        | SubmitError::TooLarge => Refusal::Bad,
        SubmitError::Unsupported => Refusal::NotImplemented,
    }
}

impl Cache {
    /// Send the call of `i` on to its origin, its body, if it has one,
    /// whole in its chunk. An abort lets go of the parts the cache kept
    /// for the upload at once.
    pub(crate) fn relay<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let w = self.conns[i].write;
        let close = (self.conns[i].close_after, false);
        let upload = match w.upload.map(|_| self.upload_id(io, i)) {
            Some(None) => return self.refuse(io, i, Refusal::Bad, close),
            Some(Some(id)) => Some(id),
            None => None,
        };
        if let (Kind::AbortMultipart, Some(id)) = (w.kind, &upload) {
            self.drop_upload(i, id);
        }
        // Every end-to-end header of the client's goes on with the call;
        // with one sent on whole, also those it names itself.
        let head = &io.buf(self.rx(i))[..self.conns[i].head_len as usize];
        let whole = matches!(w.kind, Kind::Forward | Kind::CopyObject | Kind::ListV2);
        let options = if whole {
            carry::forwarded_of(head)
        } else {
            carry::options_of(head)
        };
        // Sent once: its client decides whether to try again, and is told
        // what the origin answered the first time.
        let options = match options {
            Ok(options) => options.once(),
            Err(why) => return self.refuse(io, i, why, close),
        };
        let submitted = if whole {
            self.submit_whole(io, i, &options)
        } else {
            self.submit_call(io, i, (upload.as_ref(), &options))
        };
        match submitted {
            Ok(()) => {
                let c = &mut self.conns[i];
                (c.state, c.since, c.write.relaying) = (State::Relay, 0, true);
                // The reads of its key go to the origin until it is answered.
                self.changing += u32::from(w.changes());
            }
            Err(why) => self.refuse(io, i, refused(why), close),
        }
    }

    /// Submit the call of `i` to its origin's store: with the upload it
    /// names and the client's headers.
    fn submit_call<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        (upload, options): (Option<&UploadId>, &Options),
    ) -> Result<(), SubmitError> {
        let w = self.conns[i].write;
        let token = RELAYED + i as u64;
        let from = i * self.cfg.store.sizes.key_max as usize;
        let key = &self.keys[from..from + w.key_len as usize];
        let key = core::str::from_utf8(key).map_err(|_| SubmitError::BadKey)?;
        let s3 = self.origins.get_mut(usize::from(w.origin));
        let s3 = s3.ok_or(SubmitError::Unsupported)?;
        let body = w.chunk.map(|chunk| chunk.buf());
        let lacking = SubmitError::Unsupported;
        match w.kind {
            Kind::PutObject => {
                // The checksums the client sent, and no other.
                let put = Put::default()
                    .with_no_clobber(w.no_clobber)
                    .with_checksum(Checksum::None);
                let limit = Limit::new(u32::MAX, None);
                let body = body.ok_or(lacking)?;
                s3.put_with(io, token, key, body, w.len, &put, options, limit)
            }
            Kind::UploadPart { part } => s3.multipart_store_part_with(
                io,
                token,
                key,
                upload.ok_or(lacking)?,
                u32::from(part),
                body.ok_or(lacking)?,
                w.len,
                Checksum::None,
                options,
            ),
            Kind::CompleteMultipart => {
                let (id, manifest) = (upload.ok_or(lacking)?, body.ok_or(lacking)?);
                s3.multipart_complete_with(io, token, key, id, manifest, w.len, None, options)
            }
            Kind::AbortMultipart => {
                s3.multipart_abort_with(io, token, key, upload.ok_or(lacking)?, options)
            }
            Kind::CreateMultipart => s3.multipart_begin_with(io, token, key, false, options),
            Kind::DeleteObject => s3.erase_with(io, token, key, options),
            Kind::CopyObject
            | Kind::ListV2
            | Kind::Forward
            | Kind::GetObject
            | Kind::HeadObject
            | Kind::Notice
            | Kind::Other => Err(lacking),
        }
    }

    /// Send the call of `i` on to its origin whole, with `options`: its
    /// method, its key or none, its query as the client wrote it, and
    /// its body if it has one; the answer landing in the call's chunk
    /// for it.
    pub(crate) fn submit_whole<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        options: &Options,
    ) -> Result<(), SubmitError> {
        let c = self.conns[i];
        let w = c.write;
        let bytes: &[u8] = &io.buf(self.rx(i))[..c.head_len as usize];
        let head = parse_request(bytes, self.cfg.head_max as usize);
        let head = head.ok().flatten().ok_or(SubmitError::BadKey)?;
        let method = match request::Method::of(head.method(bytes)) {
            request::Method::Get => Method::Get,
            request::Method::Head => Method::Head,
            request::Method::Put => Method::Put,
            request::Method::Post => Method::Post,
            request::Method::Delete => Method::Delete,
            request::Method::Other => return Err(SubmitError::Unsupported),
        };
        let target = head.target(bytes);
        let query = target
            .iter()
            .position(|b| *b == b'?')
            .map_or(&[][..], |at| &target[at + 1..]);
        let mut query_room = [0u8; QUERY_TEXT_MAX];
        let query_room = query_room
            .get_mut(..query.len())
            .ok_or(SubmitError::TooLarge)?;
        query_room.copy_from_slice(query);
        // A listing's key is the prefix it asks for: it is of the bucket.
        let from = i * self.cfg.store.sizes.key_max as usize;
        let len = if w.kind == Kind::ListV2 {
            0
        } else {
            w.key_len as usize
        };
        let key = core::str::from_utf8(&self.keys[from..from + len]);
        let key = key.map_err(|_| SubmitError::BadKey)?;
        let mut call = Forward::new(method, key).with_query(query_room);
        if let Some(s) = w.stream {
            call = call.with_body_stream(s.total);
        } else if let (Some(chunk), true) = (w.chunk, w.len > 0) {
            call = call.with_body(chunk.buf(), w.len);
        }
        if let Some(into) = w.into {
            call = call.into_buf(into.buf());
        }
        let limit = Limit::new(u32::MAX, None);
        let token = RELAYED + i as u64;
        let s3 = self.origins.get_mut(usize::from(w.origin));
        s3.ok_or(SubmitError::Unsupported)?
            .forward(io, token, &call, options, limit)
    }

    /// The upload the call of `i` names, read again from its head.
    pub(crate) fn upload_id<IO: Io>(&mut self, io: &mut IO, i: usize) -> Option<UploadId> {
        let c = self.conns[i];
        let span = c.write.upload?;
        let bytes: &[u8] = &io.buf(self.rx(i))[..c.head_len as usize];
        let head = parse_request(bytes, self.cfg.head_max as usize).ok()??;
        let mut id = [0u8; UPLOAD_ID_MAX];
        let len = request::decode(span.get(head.target(bytes)), &mut id).ok()?;
        UploadId::new(&id[..len])
    }
}
