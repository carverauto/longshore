// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of the server goes into a model checker's digest. Only with the
//! `sim` feature.

use super::state::State;
use super::Server;
use longshore_common::io::BufId;
use longshore_common::sim::digest::{Digest, Digester};

impl Server {
    /// The buffers whose bytes the server writes before it reads them
    /// again: those of connections that are free or waiting to accept. A
    /// digest of the simulator may leave them out.
    pub fn dead_buffers(&self) -> impl Iterator<Item = BufId> + '_ {
        self.conns
            .iter()
            .enumerate()
            .filter(|(_, c)| matches!(c.state, State::Free | State::Accepting))
            .flat_map(|(i, _)| [self.head_buf(i), self.body_buf(i)])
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
            tags,
            tags_len,
            tags_count,
        } = self;
        d.add(&used);
        if !*used {
            return;
        }
        d.add(&target[..*target_len]);
        d.add(&len);
        d.add(&data[..*len as usize]);
        d.add(&checksum);
        d.add(&tag);
        d.add(&describing[..*describing_len]);
        d.add(&kept);
        d.add(&tags[..*tags_len]);
        d.add(&tags_count);
    }
}
