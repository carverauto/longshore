// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A call sent on to the origin through its store, with the cache's own
//! credentials: the body from the chunk it was received into, the
//! listing's document into a chunk. What the call names besides its key
//! (an upload's id, a copy's source, a listing's arguments) is read
//! again from its head, which stays in the connection's buffer until the
//! call is answered, into room on the stack.
//!
//! A listing asks the origin for no more keys than the document of a
//! page can hold in one block, as S3 lets a store answer with fewer keys
//! than asked for, and the client asks again.

use crate::cache::Cache;
use crate::carry;
use crate::conn::State;
use crate::refusal::Refusal;
use crate::relayed::changes;
use crate::request::{self, Kind};
use crate::write::{copy_source, KEY_ROOM};
use longshore_common::io::Io;
use longshore_http_client::head::parse_request;
use longshore_s3::multipart::{UploadId, UPLOAD_ID_MAX};
use longshore_s3::options::Options;
use longshore_s3::report::{Limit, Put};
use longshore_s3::s3::{Checksum, SubmitError, LIST_TOKEN_ENCODED_MAX};

/// The tokens of the calls relayed, one a connection from here: far
/// above the fills'.
pub(crate) const RELAYED: u64 = 1 << 62;

/// The bytes a listing's entry may take, its key long and escaped: what a
/// page asks for at most is the block over this.
const ENTRY_MOST: u32 = 1536;
/// The most keys S3 lists a page.
const KEYS_MOST: u32 = 1000;
/// The longest delimiter relayed.
const DELIMITER_MOST: usize = 256;

/// What a listing asks for besides its prefix, decoded.
struct ListArgs {
    delimiter: ([u8; DELIMITER_MOST], usize),
    after: ([u8; KEY_ROOM], usize),
    token: ([u8; LIST_TOKEN_ENCODED_MAX], usize),
    max_keys: u16,
}

/// The first `len` bytes of `bytes`, decoded already, as text.
fn text(bytes: &[u8], len: usize) -> &str {
    core::str::from_utf8(&bytes[..len]).unwrap_or_default()
}

/// What a submission refused is answered with.
const fn refused(why: SubmitError) -> Refusal {
    match why {
        SubmitError::Busy => Refusal::Busy,
        SubmitError::BadKey | SubmitError::BadRange | SubmitError::BadPart => Refusal::Bad,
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
        let mut source = [0u8; KEY_ROOM];
        let source_len = if w.kind == Kind::CopyObject {
            match self.source_of(io, i, &mut source) {
                Ok(len) => len,
                Err(why) => return self.refuse(io, i, why, close),
            }
        } else {
            0
        };
        let list = if w.kind == Kind::ListV2 {
            match self.list_args(io, i) {
                Some(args) => Some(args),
                None => return self.refuse(io, i, Refusal::Bad, close),
            }
        } else {
            None
        };
        let source = core::str::from_utf8(&source[..source_len]).unwrap_or_default();
        // Every end-to-end header of the client's goes on with the call.
        let head = &io.buf(self.rx(i))[..self.conns[i].head_len as usize];
        let options = match carry::options_of(head) {
            Ok(options) => options,
            Err(why) => return self.refuse(io, i, why, close),
        };
        let call = (upload.as_ref(), source, &options);
        match self.submit_call(io, i, call, list.as_ref()) {
            Ok(()) => {
                let c = &mut self.conns[i];
                (c.state, c.since, c.write.relaying) = (State::Relay, 0, true);
                // The reads of its key go to the origin until it is answered.
                self.changing += u32::from(changes(w.kind));
            }
            Err(why) => self.refuse(io, i, refused(why), close),
        }
    }

    /// Submit the call of `i` to its origin's store: with the upload
    /// it names, the source a copy names, the client's headers, and what
    /// a listing asks for.
    fn submit_call<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        (upload, source, options): (Option<&UploadId>, &str, &Options),
        list: Option<&ListArgs>,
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
                let put = Put::default().with_no_clobber(w.no_clobber);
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
            Kind::AbortMultipart => s3.multipart_abort(io, token, key, upload.ok_or(lacking)?),
            Kind::CreateMultipart => s3.multipart_begin_with(io, token, key, false, options),
            Kind::DeleteObject => s3.erase(io, token, key),
            Kind::CopyObject => s3.copy_with(io, token, source, key, options),
            Kind::ListV2 => {
                let a = list.ok_or(lacking)?;
                let delimiter = Some(text(&a.delimiter.0, a.delimiter.1));
                let into = body.ok_or(lacking)?;
                if a.token.1 > 0 {
                    let t = text(&a.token.0, a.token.1);
                    s3.list_continue(io, token, key, t, a.max_keys, delimiter, into)
                } else {
                    let after = Some(text(&a.after.0, a.after.1)).filter(|s| !s.is_empty());
                    s3.list_with(io, token, key, after, a.max_keys, delimiter, into)
                }
            }
            Kind::GetObject | Kind::HeadObject | Kind::Notice | Kind::Other => Err(lacking),
        }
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

    /// The key the copy of `i` names as its source, read again from its
    /// head into `out`: its length.
    fn source_of<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        out: &mut [u8; KEY_ROOM],
    ) -> Result<usize, Refusal> {
        let c = self.conns[i];
        let bytes: &[u8] = &io.buf(self.rx(i))[..c.head_len as usize];
        let Ok(Some(head)) = parse_request(bytes, self.cfg.head_max as usize) else {
            return Err(Refusal::Internal);
        };
        let buckets = &self.buckets;
        let found = copy_source((&head, bytes), |b| Cache::origin_of(buckets, b), out)?;
        Ok(found.1)
    }

    /// What the listing of `i` asks for besides its prefix, read again
    /// from its head. `None` if a value is malformed or too long.
    fn list_args<IO: Io>(&mut self, io: &mut IO, i: usize) -> Option<ListArgs> {
        let c = self.conns[i];
        let bytes: &[u8] = &io.buf(self.rx(i))[..c.head_len as usize];
        let head = parse_request(bytes, self.cfg.head_max as usize).ok()??;
        let target = head.target(bytes);
        let mut a = ListArgs {
            delimiter: ([0; DELIMITER_MOST], 0),
            after: ([0; KEY_ROOM], 0),
            token: ([0; LIST_TOKEN_ENCODED_MAX], 0),
            max_keys: 0,
        };
        let param = |name: &[u8], out: &mut [u8]| match request::param(target, name) {
            Some(raw) => request::decode(raw, out).ok(),
            None => Some(0),
        };
        a.delimiter.1 = param(b"delimiter", &mut a.delimiter.0)?;
        a.after.1 = param(b"start-after", &mut a.after.0)?;
        a.token.1 = param(b"continuation-token", &mut a.token.0)?;
        let asked = match request::param(target, b"max-keys") {
            None => KEYS_MOST,
            Some(digits) if !digits.is_empty() && digits.len() <= 9 => {
                let digit = |d: &u8| d.is_ascii_digit().then(|| u32::from(d - b'0'));
                digits
                    .iter()
                    .try_fold(0u32, |n, d| Some(n * 10 + digit(d)?))?
            }
            Some(_) => return None,
        };
        let page = (self.cfg.store.block() / ENTRY_MOST).max(1);
        a.max_keys = asked.min(KEYS_MOST).min(page) as u16;
        Some(a)
    }
}
