// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A connection's life: its request heads read, each answered once, and
//! its end.
//!
//! A head is parsed where it was received, and stays there until its
//! answer is sent: what it names is read from it again when the object
//! is known. GET and HEAD of an object are read (`read`); PUT, DELETE,
//! copy, the multipart calls and listing are relayed to the origin
//! (`write`, `relay`, `relayed`); every other call is sent on as it came
//! and answered as the origin answered. What
//! cannot be read as a request is answered 400 and closed, and a request
//! with a body the cache does not read is answered and closed.

use crate::cache::Cache;
use crate::cluster_calls::ClusterCall;
use crate::conn::{bit, Answer, Conn, Doc, Read, State, Want, K_CLOSE, K_PART, K_RECV, K_SEND};
use crate::hop::Route;
use crate::refusal::{self, Refusal};
use crate::request::{Kind, Request};
use crate::write::{self, Ask, KEY_ROOM};
use longshore_common::io::{Busy, Completion, Io, Op};
use longshore_http_client::head::{parse_request, RequestHead};

impl Cache {
    /// A completion of operation `kind` of connection `i`: over TLS, a
    /// send's or a receive's is its stream's.
    pub(crate) fn on_conn<IO: Io>(&mut self, io: &mut IO, i: usize, kind: u64, c: Completion) {
        #[cfg(feature = "tls-core")]
        if self.secure.is_some() && (kind == K_SEND || kind == K_RECV) && !self.conns[i].clear {
            return self.on_stream(io, i, kind, c.result());
        }
        self.on_op(io, i, kind, c.result(), c.more());
    }

    /// A completion of the cache's operation `kind` of connection `i`,
    /// with `result`: the first of a zero-copy send's if `more`.
    pub(crate) fn on_op<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        kind: u64,
        result: i32,
        more: bool,
    ) {
        let parts = u64::from(self.cfg.sizes.window);
        if kind >= K_PART + parts || self.conns[i].flying & bit(kind) == 0 {
            self.counts.stray += 1;
            return;
        }
        if kind >= K_PART {
            return self.on_part(io, (i, (kind - K_PART) as usize), result, more);
        }
        self.conns[i].flying &= !bit(kind);
        // A relay's: in any state, as one that failed ends with its close.
        if crate::hop::peer_kind(kind) || self.conns[i].state == State::Hop {
            self.on_hop(io, i, kind, result);
            if self.conns[i].state == State::Closing {
                self.free_if_closed(io, i);
            }
            return;
        }
        match (self.conns[i].state, kind) {
            (State::Closing, _) => self.free_if_closed(io, i),
            (State::Head { have }, K_RECV) => self.on_received(io, i, have, result),
            (State::Answer { off, len }, K_SEND) => self.on_sent(io, i, (off, len), result),
            (State::Inbound { have }, K_RECV) => self.on_body(io, i, have, result),
            (State::Doc { off, len }, K_SEND) => self.on_doc_sent(io, i, (off, len), result),
            (
                State::Free
                | State::Accepting
                | State::Head { .. }
                | State::Sight(_)
                | State::Wait
                | State::Answer { .. }
                | State::Body
                | State::Chunk { .. }
                | State::Inbound { .. }
                | State::Hop
                | State::Relay
                | State::Doc { .. },
                _,
            ) => self.counts.stray += 1,
        }
    }

    /// A receive into the head of `i`, which had `have` bytes, completed.
    fn on_received<IO: Io>(&mut self, io: &mut IO, i: usize, have: u32, result: i32) {
        match len_of(result) {
            // The peer finished, or the connection failed.
            0 => self.close(io, i),
            n => self.read_head(io, i, have + n),
        }
    }

    /// The receive buffer of `i` holds `have` bytes: answer the request at
    /// its start if its head is whole, read on if it is not.
    pub(crate) fn read_head<IO: Io>(&mut self, io: &mut IO, i: usize, have: u32) {
        let rx = self.rx(i);
        // The clock is read only to verify a signature's date.
        let now_secs = if self.verifies() { io.unix_secs() } else { 0 };
        let bytes: &[u8] = &io.buf(rx)[..have as usize];
        let head = match parse_request(bytes, self.cfg.head_max as usize) {
            Ok(Some(head)) => head,
            Ok(None) => {
                self.conns[i].state = State::Head { have };
                return self.submit(io, i, K_RECV);
            }
            Err(_) => return self.refuse(io, i, Refusal::Bad, (true, false)),
        };
        let fields = head.fields();
        let head_len = fields.head_len() as u32;
        // A body not read ends the connection with the answer.
        let body = fields.chunked() || fields.content_length().is_some_and(|n| n > 0);
        let close = body || fields.close();
        let bodiless = head.method(bytes) == b"HEAD";
        let c = &mut self.conns[i];
        // A call that waited for a chunk is the same request again.
        let again = matches!(c.state, State::Chunk { .. });
        // What follows a head with no body is the next request.
        (c.head_len, c.ahead) = (head_len, if close { 0 } else { have - head_len });
        (c.close_after, c.read) = (close, Read::NONE);
        // Whatever it is, the answer to a HEAD has no body.
        c.read.bodiless = bodiless;
        self.counts.requests += u64::from(!again);
        // The cluster's calls name no bucket.
        if let Some(call) = ClusterCall::of(head.method(bytes), head.target(bytes)) {
            let signed = self.signed((&head, bytes), now_secs);
            return self.cluster_call(io, i, call, (close, signed));
        }
        let (mut request, ask) = match self.check((&head, bytes), i, have, now_secs) {
            Ok(checked) => checked,
            Err(why) => return self.refuse(io, i, why, (close, bodiless)),
        };
        // A key another shard owns is served there.
        let key_max = self.cfg.store.sizes.key_max as usize;
        let key = &self.keys[i * key_max..i * key_max + request.target.key_len];
        // The deliberate bug the two nodes' exploration must find: the
        // mark is not heeded, and a request goes round while the maps
        // differ.
        let marked = fields.header(bytes, "x-longshore-hop").is_some()
            && !cfg!(longshore_mutant = "cache_hop_unmarked");
        match (self.route(request.target.origin, key), marked) {
            (Route::Here, _) => {}
            (Route::There(peer), false) => {
                let asked = write::ask(&head, bytes, have);
                return self.hop(io, i, peer, asked);
            }
            (Route::Nowhere, false) => {
                return self.refuse(io, i, Refusal::Unavailable, (close, bodiless));
            }
            // Relayed by a shard whose map differs: served, and kept
            // nowhere the owner's writes do not reach.
            (Route::There(_) | Route::Nowhere, true) => request.uncached = true,
        }
        match (request.kind, ask) {
            (Kind::GetObject | Kind::HeadObject, _) => {
                let read = &mut self.conns[i].read;
                (read.origin, read.key_len) =
                    (request.target.origin, request.target.key_len as u32);
                read.bodiless = request.kind == Kind::HeadObject;
                read.uncached = request.uncached;
                read.get_part = request.get_part;
                self.look_up(io, i);
            }
            (Kind::Notice, _) => self.notice(io, i, &request, close),
            (_, Some(ask)) => self.admit(io, i, &request, ask),
            (_, None) => self.refuse(io, i, Refusal::NotImplemented, (close, bodiless)),
        }
    }

    /// What the request of `head`, parsed from `buf` (`have` bytes of it
    /// received), on connection `i` names, its key decoded into the
    /// connection's room, if it is allowed at `now_secs`; and, for a call
    /// the cache relays, what its head says of its body. The refusal to
    /// answer if it names nothing the cache serves or is not allowed.
    fn check(
        &mut self,
        (head, buf): (&RequestHead, &[u8]),
        i: usize,
        have: u32,
        now_secs: u64,
    ) -> Result<(Request, Option<Ask>), Refusal> {
        let key_max = self.cfg.store.sizes.key_max as usize;
        let room = &mut self.keys[i * key_max..(i + 1) * key_max];
        let buckets = &self.buckets;
        let mut request = Request::read(head, buf, |b| Cache::origin_of(buckets, b), room)?;
        let mut source = [0u8; KEY_ROOM];
        let source_len = self.call_args((head, buf), i, &mut request, &mut source)?;
        let key = &self.keys[i * key_max..i * key_max + request.target.key_len];
        let source = (request.kind == Kind::CopyObject).then_some(&source[..source_len]);
        self.authorize((head, buf), &request, (key, source), now_secs)?;
        let relayed = !matches!(
            request.kind,
            Kind::GetObject | Kind::HeadObject | Kind::Notice | Kind::Other
        );
        // A call the cache has no name for goes on whole.
        Ok((request, relayed.then(|| write::ask(head, buf, have))))
    }

    /// Answer the request of `i` with `what`, and close after it if
    /// `close`; without its body if `bodiless`. Whatever the request held
    /// is let go of first.
    pub(crate) fn refuse<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        what: Refusal,
        (close, bodiless): (bool, bool),
    ) {
        // A request of the read's at the origin lands in the call's
        // chunk until it ends: no answer can follow before.
        if self.conns[i].write.relaying {
            return self.close(io, i);
        }
        self.abandon(i);
        let len = refusal::write(io.buf(self.tx(i)), what, (close, bodiless));
        let c = &mut self.conns[i];
        // No body of the read goes out.
        c.read.count = 0;
        (c.answer, c.close_after) = (Answer::Refused(what), close);
        (c.state, c.since) = (State::Answer { off: 0, len }, 0);
        self.submit(io, i, K_SEND);
    }

    /// A send of the head of `i`, which had `off` of its `len` bytes
    /// sent, completed.
    fn on_sent<IO: Io>(&mut self, io: &mut IO, i: usize, (off, len): (u32, u32), result: i32) {
        self.conns[i].since = 0;
        let off = match len_of(result) {
            // Nothing was taken: the connection failed.
            0 => return self.close(io, i),
            n => off + n,
        };
        if off < len {
            // The deliberate bug the exploration must find: the rest of an
            // answer taken short is sent from its start again.
            let from = if cfg!(longshore_mutant = "cache_short_send_starts_over") {
                0
            } else {
                off
            };
            self.conns[i].state = State::Answer { off: from, len };
            return self.submit(io, i, K_SEND);
        }
        let c = self.conns[i];
        match c.answer {
            Answer::Read(_) if c.read.count > 0 => {
                self.conns[i].state = State::Body;
                return self.pump(io, i);
            }
            // The client sends its body now.
            Answer::Continue => return self.receive(io, i, 0),
            // A listing's document follows its head, and a refusal's
            // that its connection's room did not hold.
            Answer::Relayed(_) | Answer::Shards if c.write.doc == Doc::Chunk && c.write.len > 0 => {
                let doc = State::Doc {
                    off: 0,
                    len: c.write.len,
                };
                (self.conns[i].state, self.conns[i].since) = (doc, 0);
                return self.submit(io, i, K_SEND);
            }
            Answer::Read(_)
            | Answer::Relayed(_)
            | Answer::Refused(_)
            | Answer::Noticed
            | Answer::Shards
            | Answer::Hopped(_) => {}
        }
        self.finish(io, i);
    }

    /// The answer of `i` is sent whole: count it, and close, or read the
    /// next request, of which some may be here already.
    pub(crate) fn finish<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let c = self.conns[i];
        match c.answer {
            Answer::Read(_) => {
                self.counts.reads += 1;
                self.counts.passed += u64::from(c.read.pass);
            }
            Answer::Noticed => self.counts.notices += 1,
            Answer::Shards => self.counts.shards_told += 1,
            // Counted as it began.
            Answer::Hopped(_) => {}
            // A read sent on whole is a read relayed without caching.
            Answer::Relayed(_) if c.read.forwarded => {
                self.counts.reads += 1;
                self.counts.passed += 1;
            }
            Answer::Relayed(_) => {
                self.counts.relayed += 1;
                self.counts.listings += u64::from(c.write.kind == Kind::ListV2);
            }
            Answer::Continue => {}
            Answer::Refused(Refusal::Busy) => self.counts.busy += 1,
            Answer::Refused(Refusal::Bad) => self.counts.bad += 1,
            Answer::Refused(
                Refusal::Denied
                | Refusal::NoSuchKey
                | Refusal::Unsatisfiable { .. }
                | Refusal::NotImplemented
                | Refusal::TooLarge
                | Refusal::LengthRequired
                | Refusal::Internal
                | Refusal::Unavailable,
            ) => self.counts.refused += 1,
        }
        // A listing's chunk, the last a call holds.
        self.end_write(i);
        if c.close_after || self.stopping {
            return self.close(io, i);
        }
        // What of the next request is here already goes to the start, and
        // is read as a head: answered if it is whole, read on if it is
        // not, or not begun.
        let (from, ahead) = (c.head_len as usize, c.ahead as usize);
        io.buf(self.rx(i)).copy_within(from..from + ahead, 0);
        let slot = &mut self.conns[i];
        (slot.head_len, slot.ahead, slot.since, slot.read) = (0, 0, 0, Read::NONE);
        self.read_head(io, i, ahead as u32);
    }

    /// Close connection `i`: whatever it waits for is let go of, whatever
    /// it has in flight ends with the close, and the slot is free once
    /// all of it has completed.
    pub(crate) fn close<IO: Io>(&mut self, io: &mut IO, i: usize) {
        if matches!(
            self.conns[i].state,
            State::Answer { .. } | State::Body | State::Doc { .. }
        ) {
            self.counts.cut += 1;
        }
        self.abandon(i);
        // A relay to an owner ends with its socket's close.
        self.hop_abandon(io, i);
        let c = &mut self.conns[i];
        (c.state, c.want) = (State::Closing, Want::Nothing);
        self.submit(io, i, K_CLOSE);
    }

    /// Free the closing slot `i` once nothing of it is in flight or
    /// waits to be submitted.
    pub(crate) fn free_if_closed<IO: Io>(&mut self, io: &mut IO, i: usize) {
        self.hop_wind_down(io, i);
        let c = self.conns[i];
        if c.flying != 0 || c.want != Want::Nothing || c.write.relaying || self.hops[i].is_some() {
            return;
        }
        self.end_write(i);
        self.conns[i] = Conn::FREE;
        self.counts.closed += 1;
        self.accept(io);
    }

    /// Submit operation `kind` of connection `i` as its state says, or
    /// leave it wanting if the backend has no room.
    pub(crate) fn submit<IO: Io>(&mut self, io: &mut IO, i: usize, kind: u64) {
        let sock = self.sock(i);
        let (op, want) = match (kind, self.conns[i].state) {
            (K_RECV, State::Head { have }) => (
                Op::Recv {
                    sock,
                    buf: self.rx(i),
                    off: have,
                    len: self.cfg.head_max - have,
                },
                Want::Recv,
            ),
            (K_SEND, State::Answer { off, len }) => (
                Op::Send {
                    sock,
                    buf: self.tx(i),
                    off,
                    len: len - off,
                    zero_copy: false,
                },
                Want::Send,
            ),
            (K_RECV, State::Inbound { have }) => {
                let w = self.conns[i].write;
                let Some(chunk) = w.chunk else {
                    return;
                };
                let (buf, len) = (chunk.buf(), w.len - have);
                (
                    Op::Recv {
                        sock,
                        buf,
                        off: have,
                        len,
                    },
                    Want::Recv,
                )
            }
            (K_SEND, State::Doc { off, len }) => {
                let Some(chunk) = self.conns[i].write.chunk else {
                    return;
                };
                let buf = chunk.buf();
                let send = Op::Send {
                    sock,
                    buf,
                    off,
                    len: len - off,
                    zero_copy: false,
                };
                (send, Want::Send)
            }
            (K_CLOSE, State::Closing) => (Op::Close { sock }, Want::Close),
            // A relay's to the owner, or not one of a slot in this state.
            _ => match self.hop_op(io, i, kind) {
                Some(op) => op,
                None => return,
            },
        };
        match self.put(io, i, kind, op) {
            Ok(()) => {
                self.conns[i].flying |= bit(kind);
                self.conns[i].want = Want::Nothing;
            }
            Err(Busy) => self.conns[i].want = want,
        }
    }

    /// Submit operation `kind` of connection `i`, `op`: to the backend
    /// in the clear, through the connection's stream over TLS.
    pub(crate) fn put<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        kind: u64,
        op: Op,
    ) -> Result<(), Busy> {
        // A relay's operations on its socket to the owner are in the clear.
        #[cfg(feature = "tls-core")]
        if self.secure.is_some() && !crate::hop::peer_kind(kind) && !self.conns[i].clear {
            return self.put_secure(io, i, kind, op);
        }
        io.submit(self.token(i, kind), op)
    }
}

impl Cache {
    /// A send of the listing's document of `i`, which had `off` of its
    /// `len` bytes sent, completed.
    fn on_doc_sent<IO: Io>(&mut self, io: &mut IO, i: usize, (off, len): (u32, u32), result: i32) {
        self.conns[i].since = 0;
        let off = match len_of(result) {
            // Nothing was taken: the connection failed.
            0 => return self.close(io, i),
            n => off + n,
        };
        if off < len {
            self.conns[i].state = State::Doc { off, len };
            return self.submit(io, i, K_SEND);
        }
        self.finish(io, i);
    }
}

/// The bytes a completion's result says were moved; none for an error.
pub(crate) fn len_of(result: i32) -> u32 {
    u32::try_from(result).unwrap_or(0)
}
