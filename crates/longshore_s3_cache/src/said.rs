// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the origin's answer to a call of a connection said that its
//! client is told: kept, as the answer is polled, in the connection's
//! room for it, before the origin's store answers anything else.
//!
//! Of the HEAD a read relayed without caching begins with, every line
//! that describes the object, for the head of the read's answer. Of a
//! call relayed, every line but those of the connection and the framing,
//! and its document: in the room behind them, or, for a refusal whose
//! document the room does not hold, in the call's chunk, sent after the
//! head as a listing's is. What did not come whole, or finds no room, is
//! marked so, and is never passed on cut short.

use crate::cache::Cache;
use crate::conn::{Doc, State};
use crate::forget::Forgets;
use crate::heads;
use crate::request::Kind;
use crate::store::HEADS_UNKNOWN;
use longshore_common::io::Io;
use longshore_s3::s3::SaidBody;

impl Cache {
    /// The room of connection `i` for the lines of an answer it passes on.
    fn room(&self, i: usize) -> &[u8] {
        let size = self.cfg.heads_room() as usize;
        &self.heads[i * size..(i + 1) * size]
    }

    /// The lines that describe the object of the read of `i`, relayed
    /// without caching, as its HEAD gave them.
    pub(crate) fn pass_heads(&self, i: usize) -> &[u8] {
        let len = self.conns[i].read.heads_len;
        let len = if len == HEADS_UNKNOWN { 0 } else { len };
        &self.room(i)[..len as usize]
    }

    /// The lines of the origin's answer to the call of `i` that go on to
    /// its client, if they came whole and fit.
    pub(crate) fn said_lines(&self, i: usize) -> Option<&[u8]> {
        let len = self.conns[i].write.said_len;
        (len != HEADS_UNKNOWN).then(|| &self.room(i)[..len as usize])
    }

    /// The document of the origin's answer to the call of `i`, if it is
    /// in the connection's room.
    pub(crate) fn said_doc(&self, i: usize) -> Option<&[u8]> {
        let w = self.conns[i].write;
        let at = if w.said_len == HEADS_UNKNOWN {
            0
        } else {
            w.said_len
        };
        match w.doc {
            Doc::Room(len) => Some(&self.room(i)[at as usize..(at + len) as usize]),
            Doc::None | Doc::Chunk | Doc::Lost => None,
        }
    }

    /// What of the room of `i` is in use, for a digest.
    #[cfg(feature = "sim")]
    pub(crate) fn said_of(&self, i: usize) -> &[u8] {
        let w = self.conns[i].write;
        let lines = if w.said_len == HEADS_UNKNOWN {
            0
        } else {
            w.said_len
        };
        let doc = match w.doc {
            Doc::Room(len) => len,
            Doc::None | Doc::Chunk | Doc::Lost => 0,
        };
        &self.room(i)[..(lines + doc) as usize]
    }

    /// The origin's store `n` has just been polled for the call of `i`:
    /// keep what its answer said that the client of `i` is told.
    pub(crate) fn take_said<IO: Io>(&mut self, io: &mut IO, i: usize, n: usize) {
        // A DeleteObjects may have deleted every key its body names,
        // however it was answered: forgotten before its chunk is let go.
        if self.conns[i].write.forgets == Forgets::Keys {
            self.forget_named(io, i);
        }
        let size = self.cfg.heads_room() as usize;
        let block = self.cfg.store.block() as usize;
        let Some(s3) = self.origins.get(n) else {
            return;
        };
        let room = &mut self.heads[i * size..(i + 1) * size];
        let said = s3.said_head();
        let c = &mut self.conns[i];
        if matches!(c.write.kind, Kind::GetObject | Kind::HeadObject) {
            // The HEAD the read began with: every line of its answer goes
            // with the read's, as the origin gave it. A block's GET adds
            // nothing.
            if c.state == State::Relay {
                // A `GetPart`'s range is of the byte that stood for its HEAD.
                let probe = c.read.get_part;
                let lines = said.headers().filter(|(name, _)| {
                    heads::passed(name) && !(probe && name.eq_ignore_ascii_case(b"content-range"))
                });
                let len = heads::put(room, lines).filter(|_| said.complete());
                c.read.heads_len = len.map_or(HEADS_UNKNOWN, |len| len as u32);
                c.read.said_status = said.status().unwrap_or(0);
            }
            return;
        }
        let lines = said.headers().filter(|(name, _)| heads::passed(name));
        let len = heads::put(room, lines).filter(|_| said.complete());
        c.write.said_len = len.map_or(HEADS_UNKNOWN, |len| len as u32);
        c.write.said_status = said.status().unwrap_or(0);
        c.write.said_length = said.header("content-length").and_then(decimal);
        let at = len.unwrap_or(0);
        let refused = said.status().is_some_and(|s| s >= 300) || s3.said().code().is_some();
        let whole = matches!(
            c.write.kind,
            Kind::Forward | Kind::CopyObject | Kind::ListV2
        );
        c.write.doc = match said.body() {
            SaidBody::Kept([]) => Doc::None,
            SaidBody::Kept(doc) => match room.get_mut(at..at + doc.len()) {
                Some(into) => {
                    into.copy_from_slice(doc);
                    Doc::Room(doc.len() as u32)
                }
                // Only a refusal's, or that of a call sent on whole: the
                // chunk of any other may still be the body the origin
                // acknowledged.
                None => match c
                    .write
                    .into
                    .or(c.write.chunk)
                    .filter(|_| (refused || whole) && doc.len() <= block)
                {
                    Some(chunk) => {
                        io.buf(chunk.buf())[..doc.len()].copy_from_slice(doc);
                        c.write.len = doc.len() as u32;
                        Doc::Chunk
                    }
                    None => Doc::Lost,
                },
            },
            // A listing's, in its chunk: its length is the outcome's.
            SaidBody::InBuffer { .. } if !whole => Doc::None,
            // That of a call sent on whole, in the chunk it landed in.
            SaidBody::InBuffer { len: 0 } => Doc::None,
            SaidBody::InBuffer { len: doc } => {
                c.write.len = doc;
                Doc::Chunk
            }
            SaidBody::NotKept { .. } => Doc::Lost,
        };
        // The answer of a call sent on whole is in the chunk for it: the
        // body's, sent, is let go of, and the answer's is the call's.
        if whole {
            if let Some(into) = c.write.into.take() {
                if let Some(body) = c.write.chunk.replace(into) {
                    let _: bool = self.store.release(&mut self.x, body);
                }
            }
        }
    }
}

/// The number `digits` says in decimal, if it is one.
pub(crate) fn decimal(digits: &[u8]) -> Option<u64> {
    let digits = digits.trim_ascii();
    if digits.is_empty() || digits.len() > 19 {
        return None;
    }
    digits.iter().try_fold(0u64, |n, d| {
        d.is_ascii_digit().then(|| n * 10 + u64::from(d - b'0'))
    })
}
