// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A call relayed to the origin, from its head to its relay: a PUT, a
//! DELETE, a copy, the multipart calls and a listing.
//!
//! A call is admitted only if the origin has room for one more relayed
//! call, and only as S3 would take it: a body of a declared length, of
//! one block at most, as the store sends one buffer a request. Its
//! headers go on with it (`carry`), its conditions among them; a
//! condition on a call whose request the origin's store sends without
//! the client's headers (a DELETE, an abort) is refused 501. A body is received into a
//! memory chunk taken from the store, the chunk it is stored from and,
//! if the origin acknowledges it, served from: the bytes that came
//! behind the head in the connection's buffer are moved there, the rest
//! is received straight into it. A listing's document lands in a chunk
//! too. What is refused before its body is read closes the connection,
//! as the body that follows is not read.
//!
//! A client that asks to be told before it sends its body (`Expect:
//! 100-continue`) is answered `100 Continue` first.

use crate::cache::Cache;
use crate::conn::{Answer, State, Write, K_RECV, K_SEND};
use crate::forget::Forgets;
use crate::refusal::Refusal;
use crate::request::{self, Kind, Method, Request};
use crate::serve::len_of;
use crate::store::KEY_MOST;
use crate::stream::Streamed;

use longshore_common::io::extents::Extent;
use longshore_common::io::Io;
use longshore_http_client::head::{parse_request, RequestHead};

/// Room on the stack for a key: the longest a store keeps.
pub(crate) const KEY_ROOM: usize = KEY_MOST as usize;

/// What a call's head says of its body and its conditions.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Ask {
    /// Bytes received, and the head's length, at the start of the
    /// connection's buffer.
    pub(crate) have: u32,
    pub(crate) head_len: u32,
    /// The declared length of the body.
    pub(crate) length: Option<u64>,
    /// The body is sent in chunks: of no declared length.
    pub(crate) chunked: bool,
    /// The client closes after the answer.
    pub(crate) close: bool,
    /// The client waits for `100 Continue` before it sends its body.
    pub(crate) expect: bool,
    /// `If-None-Match: *`.
    pub(crate) no_clobber: bool,
    /// Any other condition, or another header that changes what a
    /// DELETE does ([`CONDITIONS`]).
    pub(crate) conditional: bool,
}

/// The conditions S3 weighs on a write or a copy's source, and the other
/// headers that change what a DELETE does: a call whose request goes to
/// the origin without the client's headers is refused if it carries one,
/// as it would do something else without it.
const CONDITIONS: [&str; 13] = [
    "if-match",
    "if-modified-since",
    "if-unmodified-since",
    "x-amz-copy-source-if-match",
    "x-amz-copy-source-if-none-match",
    "x-amz-copy-source-if-modified-since",
    "x-amz-copy-source-if-unmodified-since",
    "x-amz-if-match-last-modified-time",
    "x-amz-if-match-size",
    "x-amz-mfa",
    "x-amz-bypass-governance-retention",
    "x-amz-expected-bucket-owner",
    "x-amz-request-payer",
];

/// What `head`, parsed from the first `have` bytes of `buf`, says of its
/// call's body and conditions.
pub(crate) fn ask(head: &RequestHead, buf: &[u8], have: u32) -> Ask {
    let f = head.fields();
    let none_match = f.header(buf, "if-none-match").map(<[u8]>::trim_ascii);
    let other = CONDITIONS.iter().any(|name| f.header(buf, name).is_some());
    let expect = f.header(buf, "expect");
    Ask {
        have,
        head_len: f.head_len() as u32,
        length: f.content_length(),
        chunked: f.chunked(),
        close: f.close(),
        expect: expect.is_some_and(|v| v.trim_ascii().eq_ignore_ascii_case(b"100-continue")),
        no_clobber: none_match == Some(b"*"),
        conditional: other || none_match.is_some_and(|v| v != b"*"),
    }
}

/// The key a copy names as its source, in `head` parsed from `buf`,
/// decoded into `out`: its origin, found by `origin_of`, and its
/// length, for its client's right to read it to be weighed: of any
/// version of it (`?versionId=`), which the copy, sent on whole, names
/// to the origin as the client did. One that does not read is refused
/// 400.
pub(crate) fn copy_source<F>(
    (head, buf): (&RequestHead, &[u8]),
    origin_of: F,
    out: &mut [u8; KEY_ROOM],
) -> Result<(u16, usize), Refusal>
where
    F: Fn(&[u8]) -> Option<u16>,
{
    let value = head.fields().header(buf, "x-amz-copy-source");
    let value = value.ok_or(Refusal::Bad)?.trim_ascii();
    let value = value.strip_prefix(b"/").unwrap_or(value);
    let value = match value.iter().position(|b| *b == b'?') {
        Some(at) if value[at + 1..].starts_with(b"versionId=") => &value[..at],
        Some(_) => return Err(Refusal::Bad),
        None => value,
    };
    let slash = value.iter().position(|b| *b == b'/').ok_or(Refusal::Bad)?;
    let (bucket, raw) = (&value[..slash], &value[slash + 1..]);
    let origin = origin_of(bucket).ok_or(Refusal::NotImplemented)?;
    if raw.is_empty() {
        return Err(Refusal::Bad);
    }
    let len = request::decode(raw, out).map_err(|_| Refusal::Bad)?;
    Ok((origin, len))
}

impl Cache {
    /// What the call `request` of `head`, parsed from `buf`, on
    /// connection `i` names besides its key: a listing's prefix, decoded
    /// into the connection's room for a key in place of the key it has
    /// not; a copy's source, decoded into `source`, of the origin the
    /// copy is to: its length. Refused if either does not read, or the
    /// source is of another origin.
    pub(crate) fn call_args(
        &mut self,
        (head, buf): (&RequestHead, &[u8]),
        i: usize,
        request: &mut Request,
        source: &mut [u8; KEY_ROOM],
    ) -> Result<usize, Refusal> {
        if request.kind == Kind::ListV2 {
            let key_max = self.cfg.store.sizes.key_max as usize;
            let room = &mut self.keys[i * key_max..(i + 1) * key_max];
            let raw = request::param(head.target(buf), b"prefix").unwrap_or_default();
            request.target.key_len = request::decode(raw, room).map_err(|_| Refusal::Bad)?;
            return Ok(0);
        }
        if request.kind != Kind::CopyObject {
            return Ok(0);
        }
        let buckets = &self.buckets;
        let (origin, len) = copy_source((head, buf), |b| Cache::origin_of(buckets, b), source)?;
        if origin != request.target.origin {
            return Err(Refusal::NotImplemented);
        }
        Ok(len)
    }

    /// Admit the call `request` of connection `i`, whose head says
    /// `ask`, its key at the start of the connection's room for one:
    /// receive its body, or relay it now. Refused, and the connection
    /// closed if a body follows, if S3 would not take it, the origin has
    /// no room for it, or the store has no chunk for its body.
    pub(crate) fn admit<IO: Io>(&mut self, io: &mut IO, i: usize, request: &Request, ask: Ask) {
        let origin = request.target.origin;
        let block = self.cfg.store.block();
        let declared = ask.length.unwrap_or(0);
        // A body of more than a block is relayed as it arrives, its call
        // sent on whole: a PUT's, a part's, or another call's.
        let streamed = declared > u64::from(block)
            && matches!(
                request.kind,
                Kind::PutObject | Kind::UploadPart { .. } | Kind::Forward
            );
        let kind = if streamed {
            Kind::Forward
        } else {
            request.kind
        };
        // A call sent on whole may have a body or not; these must.
        let sized = matches!(
            kind,
            Kind::PutObject | Kind::UploadPart { .. } | Kind::CompleteMultipart
        );
        let whole = matches!(kind, Kind::Forward | Kind::CopyObject | Kind::ListV2);
        let body = sized || kind == Kind::Forward;
        let no_clobber = ask.no_clobber && kind == Kind::PutObject;
        let close = (ask.chunked || declared > 0 || ask.close, false);
        if let Some(why) = self.refusal_of_call(origin, (sized, body, streamed), &ask) {
            return self.refuse(io, i, why, close);
        }
        // None free now, as when every victim is being written to disk:
        // the call waits for one, its body left in the socket, and is
        // read again at the next poll, within the answer's bound
        // (`bounds`).
        // The body's chunk, which a listing's document lands in; and the
        // chunk the answer to a call sent on whole lands in.
        let held = sized || declared > 0;
        let needs = usize::from(held) + usize::from(whole);
        let Some((first, second)) = self.take_chunks(needs) else {
            return self.short_of_chunk(i, ask.have);
        };
        let (chunk, into) = if held { (first, second) } else { (None, first) };
        let forgets = if request.kind == Kind::Forward {
            self.forgets_of(io, i, request)
        } else if streamed && request.kind == Kind::PutObject {
            // A PUT relayed as it arrives changes its object, and keeps
            // nothing of it.
            Forgets::Key
        } else {
            Forgets::Nothing
        };
        let stream = streamed.then(|| Streamed::new(declared, ask.expect));
        let len = stream.map_or(declared as u32, |s| s.piece_len(block));
        self.writing[usize::from(origin)] += 1;
        let c = &mut self.conns[i];
        c.write = Write {
            kind,
            origin,
            key_len: request.target.key_len as u32,
            chunk,
            len,
            no_clobber,
            upload: request.upload,
            counted: true,
            relaying: false,
            overlapped: false,
            wrote: self.wrote,
            into,
            forgets,
            customer_key: request.customer_key,
            stream,
            ..Write::NONE
        };
        (c.close_after, c.ahead) = (ask.close, ask.have - ask.head_len);
        if streamed {
            return self.relay_streamed(io, i, request, ask.expect);
        }
        if body && declared > 0 {
            return self.take_body(io, i, ask.expect);
        }
        self.relay(io, i);
    }

    /// Why a call to `origin` that `sized` must say its body's length,
    /// may have a `body`, and is `streamed` if it is longer than a block,
    /// whose head says `ask`, is refused; `None` if it is not.
    fn refusal_of_call(
        &self,
        origin: u16,
        (sized, body, streamed): (bool, bool, bool),
        ask: &Ask,
    ) -> Option<Refusal> {
        let declared = ask.length.unwrap_or(0);
        let room = self.writing.get(usize::from(origin)).copied();
        if ask.chunked || (sized && ask.length.is_none()) {
            Some(Refusal::LengthRequired)
        } else if !body && (ask.chunked || declared > 0) {
            Some(Refusal::NotImplemented)
        } else if declared > u64::from(self.cfg.store.block()) && !streamed {
            Some(Refusal::TooLarge)
        } else if room.is_none_or(|n| n >= self.cfg.relays()) {
            Some(Refusal::Busy)
        } else {
            None
        }
    }

    /// Send the call of `i` on to its origin at once, its body to follow
    /// as it arrives; and receive that body. A part so relayed is not
    /// kept: neither is its upload.
    fn relay_streamed<IO: Io>(&mut self, io: &mut IO, i: usize, request: &Request, expect: bool) {
        self.counts.streams += 1;
        if let (Kind::UploadPart { .. }, Some(id)) = (request.kind, self.upload_id(io, i)) {
            self.drop_upload(i, &id);
        }
        self.relay(io, i);
        if self.conns[i].write.relaying {
            self.take_body(io, i, expect);
        }
    }

    /// `needs` chunks of the store, at most two, or none if it has not
    /// that many free now.
    fn take_chunks(&mut self, needs: usize) -> Option<(Option<Extent>, Option<Extent>)> {
        let first = match needs {
            0 => return Some((None, None)),
            _ => self.store.take(&mut self.x)?,
        };
        if needs == 1 {
            return Some((Some(first), None));
        }
        match self.store.take(&mut self.x) {
            Some(second) => Some((Some(first), Some(second))),
            None => {
                let _: bool = self.store.release(&mut self.x, first);
                None
            }
        }
    }

    /// What of the store the call `request` of `i`, sent on whole, may
    /// change at the origin: a read nothing; a DeleteObjects every key
    /// its body names; any other call the object at its key, if it has
    /// one.
    fn forgets_of<IO: Io>(&self, io: &mut IO, i: usize, request: &Request) -> Forgets {
        let bytes: &[u8] = &io.buf(self.rx(i))[..self.conns[i].head_len as usize];
        let target = parse_request(bytes, self.cfg.head_max as usize)
            .ok()
            .flatten()
            .map(|head| head.target(bytes));
        let deletes = target.is_some_and(|t| request::param(t, b"delete").is_some());
        match request.method {
            Method::Get | Method::Head => Forgets::Nothing,
            Method::Post if deletes && request.target.key_len == 0 => Forgets::Keys,
            Method::Put | Method::Post | Method::Delete | Method::Other
                if request.target.key_len > 0 =>
            {
                Forgets::Key
            }
            // A call on the bucket changes no object, but for those its
            // body names.
            Method::Put | Method::Post | Method::Delete | Method::Other => Forgets::Nothing,
        }
    }

    /// The call of `i`, whose head is the first `have` bytes received,
    /// waits for a chunk: its bound starts when it first does.
    fn short_of_chunk(&mut self, i: usize, have: u32) {
        let c = &mut self.conns[i];
        if !matches!(c.state, State::Chunk { .. }) {
            c.since = 0;
        }
        c.state = State::Chunk { have };
    }

    /// The body of the call of `i` is to be received: what came behind
    /// its head is moved into its chunk, and the rest is received there,
    /// after `100 Continue` if the client waits for it and has sent
    /// nothing of it yet.
    fn take_body<IO: Io>(&mut self, io: &mut IO, i: usize, expect: bool) {
        let c = self.conns[i];
        let Some(chunk) = c.write.chunk else {
            return self.refuse(io, i, Refusal::Internal, (true, false));
        };
        let moved = c.ahead.min(c.write.len);
        if moved > 0 {
            let from = c.head_len as usize;
            let (rx, into) = io.buf_pair(self.rx(i), chunk.buf());
            into[..moved as usize].copy_from_slice(&rx[from..from + moved as usize]);
        }
        let slot = &mut self.conns[i];
        // What follows the body is the next request.
        (slot.head_len, slot.ahead) = (c.head_len + moved, c.ahead - moved);
        if moved == c.write.len {
            return match c.write.stream {
                Some(_) => self.piece_filled(io, i),
                None => self.relay(io, i),
            };
        }
        // A body relayed as it arrives is asked for once the origin asked.
        if let Some(s) = self.conns[i].write.stream.as_mut() {
            s.waiting &= expect && moved == 0;
            if s.waiting {
                self.conns[i].state = State::Relay;
                return;
            }
        }
        if expect && moved == 0 {
            return self.tell_continue(io, i);
        }
        self.receive(io, i, moved);
    }

    /// Tell the client of `i` `100 Continue`: it sends its body once it has
    /// it, which is received then.
    pub(crate) fn tell_continue<IO: Io>(&mut self, io: &mut IO, i: usize) {
        const CONTINUE: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";
        io.buf(self.tx(i))[..CONTINUE.len()].copy_from_slice(CONTINUE);
        let answering = &mut self.conns[i];
        answering.answer = Answer::Continue;
        let len = CONTINUE.len() as u32;
        (answering.state, answering.since) = (State::Answer { off: 0, len }, 0);
        self.submit(io, i, K_SEND);
    }

    /// Receive the body of the call of `i`, `have` bytes of which are in
    /// its chunk.
    pub(crate) fn receive<IO: Io>(&mut self, io: &mut IO, i: usize, have: u32) {
        (self.conns[i].state, self.conns[i].since) = (State::Inbound { have }, 0);
        self.submit(io, i, K_RECV);
    }

    /// A receive into the body of the call of `i`, which had `have` of
    /// its bytes, completed: relay the call once its body is whole.
    pub(crate) fn on_body<IO: Io>(&mut self, io: &mut IO, i: usize, have: u32, result: i32) {
        let have = match len_of(result) {
            // The peer finished, or the connection failed: nothing of the
            // call reached the origin.
            0 => return self.close(io, i),
            n => have + n,
        };
        let w = self.conns[i].write;
        if w.stream.is_some_and(|s| s.early) {
            return self.drained(io, i, have);
        }
        if have >= w.len {
            return match w.stream {
                Some(_) => self.piece_filled(io, i),
                None => self.relay(io, i),
            };
        }
        self.receive(io, i, have);
    }

    /// Let go of the call of `i`: of its chunk, and of its room at the
    /// origin if it holds it still. Only once nothing in flight uses the
    /// chunk.
    pub(crate) fn end_write(&mut self, i: usize) {
        let w = self.conns[i].write;
        self.let_go_ring(i);
        for chunk in w.chunks() {
            let _: bool = self.store.release(&mut self.x, chunk);
        }
        if w.counted {
            if let Some(n) = self.writing.get_mut(usize::from(w.origin)) {
                *n -= 1;
            }
        }
        self.conns[i].write = Write::NONE;
    }

    /// Whether the call of `i` may let go of what it holds now: nothing
    /// of it is at the origin or in flight on its socket.
    pub(crate) fn write_idle(&self, i: usize) -> bool {
        let c = &self.conns[i];
        c.write.kind != Kind::Other && !c.write.relaying && c.flying == 0
    }
}
