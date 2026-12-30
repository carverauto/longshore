// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of the server goes into a model checker's digest.

use super::state::State;
use super::Server;
use longshore_common::digest::{Digest, Digester};
use longshore_common::io::BufId;

impl Server {
    /// The buffers whose bytes the server writes before it reads them
    /// again: those of connections that are free or waiting to accept. A
    /// digest of the simulator may leave them out.
    ///
    /// For tests and model checkers; not covered by the crate's stability
    /// promise.
    pub fn dead_buffers(&self) -> impl Iterator<Item = BufId> + '_ {
        self.conns
            .iter()
            .enumerate()
            .filter(|(_, c)| matches!(c.state, State::Free | State::Accepting))
            .flat_map(|(i, _)| [self.head_buf(i), self.body_buf(i)])
    }

    /// Each connection's head and body buffers with the byte range `[from, to)`
    /// the server will read before overwriting it (`0..0` when no bytes are
    /// live). A digest of the simulator may leave these buffers out and hash
    /// the live slices instead.
    ///
    /// For tests and model checkers; not covered by the crate's stability
    /// promise.
    pub fn live_buffers(&self) -> impl Iterator<Item = (BufId, u32, u32)> + '_ {
        self.conns.iter().enumerate().flat_map(|(i, c)| {
            let (head, body) = match c.state {
                State::Free | State::Accepting | State::Stalled | State::Closing => {
                    ((0, 0), (0, 0))
                }
                #[cfg(feature = "tls-core")]
                State::Handshake => ((0, 0), (0, 0)),
                State::RecvHead { have } => ((0, have), (0, 0)),
                State::RecvBody { have } => ((0, 0), (0, have)),
                State::SendHead { off } => ((off, c.head_len), (0, c.body_len)),
                State::SendBody { off } => ((0, 0), (off, c.body_len)),
            };
            [
                (self.head_buf(i), head.0, head.1),
                (self.body_buf(i), body.0, body.1),
            ]
        })
    }
}

/// Everything that can change what the server does next. Every field is
/// named, so that a new one cannot be left out without a decision.
impl Digest for Server {
    fn digest(&self, d: &mut Digester) {
        let Server {
            // Fixed when the server is built.
            cfg: _,
            conns,
            streams,
            #[cfg(feature = "tls-core")]
            tls,
            objects,
            // Scratch: filled in full before every read, when a multipart
            // upload completes.
            assembly: _,
            uploads,
            upload_keys,
            uploads_begun,
            erase_denied,
            list_only_under,
            bucket,
            script,
            script_head,
            script_len,
            accepting,
            allowed_keys,
            allowed_count,
            session_token,
            verify,
            versions,
            object_lock,
            encrypts,
            sha256,
            // Counts for the owner; the server never reads them.
            accepted: _,
            closed: _,
            // Read: the count goes into the request ids the server gives.
            requests,
        } = self;
        #[cfg(feature = "tls-core")]
        assert!(
            tls.is_none(),
            "a TLS server has no digest: explorations are of plain servers"
        );
        d.add(&conns);
        streams.digest(d);
        objects.digest(d);
        d.add(&uploads);
        d.add(&upload_keys);
        d.add(&uploads_begun);
        d.add(&erase_denied);
        d.add(&list_only_under);
        d.add(&bucket);
        d.add(&script);
        d.add(&script_head);
        d.add(&script_len);
        d.add(&accepting);
        d.add(&allowed_keys);
        d.add(&allowed_count);
        d.add(&session_token);
        d.add(&verify);
        d.add(&versions);
        d.add(&object_lock);
        d.add(&encrypts);
        d.add(&sha256);
        d.add(&requests);
    }
}

/// An object slot. An empty one is rewritten in full before it is read, so
/// only its being empty goes in; a stored one goes in by what it holds, its
/// bytes and names up to their lengths and not the room behind them.
impl Digest for super::object::Object {
    fn digest(&self, d: &mut Digester) {
        let super::object::Object {
            target,
            target_len,
            len,
            data,
            used,
            checksum,
            tag,
            describing,
            describing_len,
            kept,
            lock,
            tags,
            tags_len,
            tags_count,
            data_digest,
            upload,
            part_lens,
            parts,
        } = self;
        d.add(&used);
        if !*used {
            return;
        }
        d.add(&target[..*target_len]);
        d.add(&len);
        // The bytes as their own digest, kept until they are written again.
        let of_data = || {
            let mut f = Digester::new();
            f.add(&data[..*len as usize]);
            f.digest()
        };
        let bytes = match data_digest.get() {
            Some(held) => {
                if checking() {
                    assert_eq!(held, of_data(), "an object's kept digest is stale");
                }
                held
            }
            None => {
                let fresh = of_data();
                data_digest.set(Some(fresh));
                fresh
            }
        };
        d.add(&bytes);
        d.add(&checksum);
        d.add(&tag);
        d.add(&describing[..*describing_len]);
        d.add(&kept);
        d.add(&lock);
        d.add(&tags[..*tags_len]);
        d.add(&tags_count);
        // What a `GetPart` of the upload it was completed from reads.
        d.add(&upload);
        if *upload != 0 {
            d.add(&part_lens[..usize::from(*parts)]);
        }
    }
}

/// Whether every kept object digest is checked against a fresh one
/// (`LONGSHORE_DIGEST_CHECK`).
fn checking() -> bool {
    static CHECKING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CHECKING.get_or_init(|| std::env::var_os("LONGSHORE_DIGEST_CHECK").is_some())
}
