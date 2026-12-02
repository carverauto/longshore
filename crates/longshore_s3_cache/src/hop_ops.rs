// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The steps of a relay to the owner: each operation as its phase says,
//! and where each completion takes it.

use super::{shard_socket_name, Hop, Peer, Phase, K_HOP_OPEN, K_HOP_RECV, K_HOP_SEND, PATH_MOST};
use crate::cache::Cache;
use crate::conn::{Want, K_RECV, K_SEND};
use longshore_common::io::{Io, Op};
use longshore_http_client::head::parse_response;

/// Where a completion takes a relay.
enum Step {
    /// To `phase`, by an operation of kind `kind`.
    Next(Phase, u64),
    /// Nowhere: it failed.
    Failed,
    /// Not one of the relay's at this phase.
    Stray,
}

/// An answer's body that runs until the owner closes: one of no declared
/// length.
const TO_END: u64 = u64::MAX;

impl Cache {
    /// The operation `kind` of the relay of `i` as its phase says: a
    /// client's send or receive goes by the connection's own kinds.
    pub(crate) fn hop_op(&self, io: &mut impl Io, i: usize, kind: u64) -> Option<(Op, Want)> {
        let hop = self.hops[i]?;
        let op = match hop.phase {
            Phase::Open | Phase::Shut => self.open_op(io, i, kind, hop)?,
            Phase::PushHead { .. }
            | Phase::PushEarly { .. }
            | Phase::Tell { .. }
            | Phase::PullBody { .. }
            | Phase::PushBody { .. } => self.request_op(i, kind, hop)?,
            Phase::PullHead { .. }
            | Phase::PassHead { .. }
            | Phase::PullAnswer
            | Phase::PassAnswer { .. } => self.answer_op(i, kind, hop)?,
        };
        let want = match kind {
            K_RECV => Want::Recv,
            K_SEND => Want::Send,
            _ => Want::Hop(kind as u8),
        };
        Some((op, want))
    }

    /// The connect to the owner, or the close of the socket to it.
    fn open_op(&self, io: &mut impl Io, i: usize, kind: u64, hop: Hop) -> Option<Op> {
        let sock = self.hop_sock(i);
        match (kind, hop.phase, hop.peer) {
            (K_HOP_OPEN, Phase::Open, Peer::Tcp(addr)) => Some(Op::Connect { sock, addr }),
            // The path in the chunk, which nothing uses yet.
            (K_HOP_OPEN, Phase::Open, Peer::Unix(core)) => {
                let buf = hop.chunk?.buf();
                let len = self.unix_path(core, io.buf(buf))?;
                Some(Op::ConnectUnix {
                    sock,
                    path_buf: buf,
                    path_off: 0,
                    path_len: len,
                })
            }
            (k, Phase::Shut, _) if k == u64::from(hop.shut) => Some(Op::Close { sock }),
            _ => None,
        }
    }

    /// An operation that takes the request to the owner.
    fn request_op(&self, i: usize, kind: u64, hop: Hop) -> Option<Op> {
        let (peer, client) = (self.hop_sock(i), self.sock(i));
        let block = self.cfg.store.block();
        let chunk = hop.chunk.map(|c| c.buf());
        let send = |sock, buf, off, len| Op::Send {
            sock,
            buf,
            off,
            len,
            zero_copy: false,
        };
        Some(match (kind, hop.phase) {
            (K_HOP_SEND, Phase::PushHead { off }) => send(peer, self.tx(i), off, hop.head - off),
            (K_HOP_SEND, Phase::PushEarly { off }) => {
                send(peer, self.rx(i), hop.early.0 + off, hop.early.1 - off)
            }
            (K_SEND, Phase::Tell { off, len }) => send(client, self.tx(i), off, len - off),
            (K_RECV, Phase::PullBody { have }) => Op::Recv {
                sock: client,
                buf: chunk?,
                off: have,
                len: (hop.body_left.min(u64::from(block)) as u32) - have,
            },
            (K_HOP_SEND, Phase::PushBody { off, len }) => send(peer, chunk?, off, len - off),
            _ => return None,
        })
    }

    /// An operation that takes the owner's answer to the client.
    fn answer_op(&self, i: usize, kind: u64, hop: Hop) -> Option<Op> {
        let (peer, client) = (self.hop_sock(i), self.sock(i));
        let block = self.cfg.store.block();
        let chunk = hop.chunk.map(|c| c.buf());
        let send = |buf, off, len| Op::Send {
            sock: client,
            buf,
            off,
            len,
            zero_copy: false,
        };
        Some(match (kind, hop.phase) {
            (K_HOP_RECV, Phase::PullHead { have }) => Op::Recv {
                sock: peer,
                buf: self.tx(i),
                off: have,
                len: self.cfg.head_max - have,
            },
            (K_SEND, Phase::PassHead { off, len }) => send(self.tx(i), off, len - off),
            (K_HOP_RECV, Phase::PullAnswer) => Op::Recv {
                sock: peer,
                buf: chunk?,
                off: 0,
                len: hop.answer_left.min(u64::from(block)) as u32,
            },
            (K_SEND, Phase::PassAnswer { off, len }) => send(chunk?, off, len - off),
            _ => return None,
        })
    }

    /// The path of core `core`'s socket into `out`, NUL ended: its length
    /// with the NUL, or `None` if the cache knows no directory for them.
    fn unix_path(&self, core: u16, out: &mut [u8]) -> Option<u32> {
        let dir = self.cluster.as_ref()?.unix_dir()?;
        let mut name = [0u8; 32];
        let name = shard_socket_name(core, &mut name);
        let len = dir.len() + 1 + name.len();
        if len > PATH_MOST || out.len() <= len {
            return None;
        }
        out[..dir.len()].copy_from_slice(dir);
        out[dir.len()] = b'/';
        out[dir.len() + 1..len].copy_from_slice(name);
        out[len] = 0;
        Some(len as u32 + 1)
    }

    /// A completion of the relay of `i`'s operation `kind`, with `result`.
    pub(crate) fn on_hop<IO: Io>(&mut self, io: &mut IO, i: usize, kind: u64, result: i32) {
        let Some(mut hop) = self.hops[i] else {
            self.counts.stray += 1;
            return;
        };
        // What is left of a relay that failed or is over.
        if hop.failed {
            return self.hop_settle(io, i, kind);
        }
        // Each step is progress: the bound runs from it.
        self.conns[i].since = 0;
        let moved = u32::try_from(result).ok().filter(|n| *n > 0);
        let step = match (kind, hop.phase) {
            (K_HOP_OPEN, Phase::Open) if result >= 0 => {
                hop.open = true;
                Step::Next(Phase::PushHead { off: 0 }, K_HOP_SEND)
            }
            (k, Phase::Shut) if k == u64::from(hop.shut) => {
                hop.open = false;
                self.hops[i] = Some(hop);
                return self.hop_done(io, i);
            }
            (K_HOP_RECV, Phase::PullHead { have }) => match moved {
                Some(n) => return self.hop_head(io, i, have + n),
                None => Step::Failed,
            },
            (K_HOP_OPEN, Phase::Open) => Step::Failed,
            (_, Phase::PassHead { .. } | Phase::PullAnswer | Phase::PassAnswer { .. }) => {
                answer_step(&mut hop, kind, (result, moved))
            }
            _ => self.request_step(&mut hop, kind, moved),
        };
        match step {
            Step::Next(phase, next) => {
                hop.phase = phase;
                self.hops[i] = Some(hop);
                self.hop_submit(io, i, next);
            }
            Step::Failed => self.hop_failed(io, i),
            Step::Stray => self.counts.stray += 1,
        }
    }

    /// Where a completion of kind `kind` that moved `moved` bytes takes
    /// `hop` as it sends the request on.
    fn request_step(&self, hop: &mut Hop, kind: u64, moved: Option<u32>) -> Step {
        let Some(n) = moved else {
            return Step::Failed;
        };
        // Past the head and what came with it: the body if the client may
        // send it, the owner's head if not.
        let after = |h: &Hop| {
            if h.body_left > 0 && !h.tell {
                Step::Next(Phase::PullBody { have: 0 }, K_RECV)
            } else {
                Step::Next(Phase::PullHead { have: 0 }, K_HOP_RECV)
            }
        };
        match (kind, hop.phase) {
            (K_HOP_SEND, Phase::PushHead { off }) if off + n < hop.head => {
                Step::Next(Phase::PushHead { off: off + n }, K_HOP_SEND)
            }
            (K_HOP_SEND, Phase::PushHead { .. }) if hop.early.1 > 0 => {
                Step::Next(Phase::PushEarly { off: 0 }, K_HOP_SEND)
            }
            (K_HOP_SEND, Phase::PushEarly { off }) if off + n < hop.early.1 => {
                Step::Next(Phase::PushEarly { off: off + n }, K_HOP_SEND)
            }
            (K_HOP_SEND, Phase::PushHead { .. } | Phase::PushEarly { .. }) => after(hop),
            (K_SEND, Phase::Tell { off, len }) if off + n < len => {
                Step::Next(Phase::Tell { off: off + n, len }, K_SEND)
            }
            (K_SEND, Phase::Tell { .. }) => Step::Next(Phase::PullBody { have: 0 }, K_RECV),
            (K_RECV, Phase::PullBody { have }) => {
                let have = have + n;
                let want = hop.body_left.min(u64::from(self.cfg.store.block())) as u32;
                if have < want {
                    Step::Next(Phase::PullBody { have }, K_RECV)
                } else {
                    Step::Next(Phase::PushBody { off: 0, len: have }, K_HOP_SEND)
                }
            }
            (K_HOP_SEND, Phase::PushBody { off, len }) if off + n < len => {
                Step::Next(Phase::PushBody { off: off + n, len }, K_HOP_SEND)
            }
            (K_HOP_SEND, Phase::PushBody { len, .. }) => {
                hop.body_left -= u64::from(len);
                after(hop)
            }
            _ => Step::Stray,
        }
    }

    /// The owner's head is `have` bytes into the answer buffer, maybe
    /// whole: pass it on once it is; a `100 Continue` to a client that
    /// waits for it, or past it to what follows.
    fn hop_head<IO: Io>(&mut self, io: &mut IO, i: usize, have: u32) {
        let Some(mut hop) = self.hops[i] else {
            return;
        };
        let bytes = &io.buf(self.tx(i))[..have as usize];
        let head = match parse_response(bytes, self.cfg.head_max as usize) {
            Ok(Some(head)) => head,
            Ok(None) if have < self.cfg.head_max => {
                hop.phase = Phase::PullHead { have };
                self.hops[i] = Some(hop);
                return self.hop_submit(io, i, K_HOP_RECV);
            }
            Ok(None) | Err(_) => return self.hop_failed(io, i),
        };
        let head_len = head.fields().head_len() as u32;
        match (head.status(), hop.tell) {
            // The owner takes the body: the client, which waits, is told.
            (100, true) if have == head_len => {
                hop.tell = false;
                hop.phase = Phase::Tell {
                    off: 0,
                    len: head_len,
                };
                self.hops[i] = Some(hop);
                return self.hop_submit(io, i, K_SEND);
            }
            (100, true) => return self.hop_failed(io, i),
            // What follows is the answer.
            (100, false) => {
                io.buf(self.tx(i))
                    .copy_within(head_len as usize..have as usize, 0);
                return self.hop_head(io, i, have - head_len);
            }
            // Refused on its head: the client sent none of its body, and
            // may yet, which ends the connection after the answer.
            (_, true) => {
                (hop.tell, hop.body_left) = (false, 0);
                self.conns[i].close_after = true;
            }
            (_, false) => {}
        }
        let f = head.fields();
        let bodiless = self.conns[i].read.bodiless || matches!(head.status(), 204 | 304);
        let came = u64::from(have - head_len);
        hop.answer_left = match f.content_length() {
            _ if bodiless => 0,
            Some(length) if !f.chunked() => length.saturating_sub(came),
            // Of no declared length: until the owner closes, and the
            // client's connection with it.
            _ => TO_END,
        };
        if f.close() || hop.answer_left == TO_END {
            self.conns[i].close_after = true;
        }
        hop.status = head.status();
        hop.phase = Phase::PassHead { off: 0, len: have };
        self.hops[i] = Some(hop);
        self.hop_submit(io, i, K_SEND);
    }
}

/// Where a completion of kind `kind`, with `result` and `moved` bytes,
/// takes `hop` as it passes the owner's answer on.
fn answer_step(hop: &mut Hop, kind: u64, (result, moved): (i32, Option<u32>)) -> Step {
    let past = |h: &Hop| {
        if h.answer_left > 0 {
            Step::Next(Phase::PullAnswer, K_HOP_RECV)
        } else {
            Step::Next(Phase::Shut, K_HOP_OPEN)
        }
    };
    match (kind, hop.phase, moved) {
        (K_SEND, Phase::PassHead { off, len }, Some(n)) if off + n < len => {
            Step::Next(Phase::PassHead { off: off + n, len }, K_SEND)
        }
        (K_SEND, Phase::PassHead { .. }, Some(_)) => past(hop),
        (K_HOP_RECV, Phase::PullAnswer, Some(n)) => {
            Step::Next(Phase::PassAnswer { off: 0, len: n }, K_SEND)
        }
        // The owner closed: the end of an answer of no declared length.
        (K_HOP_RECV, Phase::PullAnswer, None) if result == 0 && hop.answer_left == TO_END => {
            hop.answer_left = 0;
            Step::Next(Phase::Shut, K_HOP_OPEN)
        }
        (K_SEND, Phase::PassAnswer { off, len }, Some(n)) if off + n < len => {
            Step::Next(Phase::PassAnswer { off: off + n, len }, K_SEND)
        }
        (K_SEND, Phase::PassAnswer { len, .. }, Some(_)) => {
            if hop.answer_left != TO_END {
                hop.answer_left -= u64::from(len);
            }
            past(hop)
        }
        (K_SEND | K_HOP_RECV, _, None) => Step::Failed,
        _ => Step::Stray,
    }
}
