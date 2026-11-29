// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of the server goes into a model checker's digest. Only with the
//! `sim` feature.

use super::state::State;
use super::Server;
use core::hash::{Hash, Hasher};
use longshore_common::io::BufId;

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
impl Hash for Server {
    fn hash<H: Hasher>(&self, h: &mut H) {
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
        conns.hash(h);
        streams.hash(h);
        objects.hash(h);
        uploads.hash(h);
        uploads_begun.hash(h);
        erase_denied.hash(h);
        list_only_under.hash(h);
        bucket.hash(h);
        script.hash(h);
        script_head.hash(h);
        script_len.hash(h);
        accepting.hash(h);
        allowed_keys.hash(h);
        allowed_count.hash(h);
        session_token.hash(h);
        verify.hash(h);
        versions.hash(h);
        encrypts.hash(h);
        sha256.hash(h);
        requests.hash(h);
    }
}

/// An object slot. An empty one is rewritten in full before it is read, so
/// only its being empty goes in; a stored one goes in by what it holds, its
/// bytes and names up to their lengths and not the room behind them.
impl Hash for super::object::Object {
    fn hash<H: Hasher>(&self, h: &mut H) {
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
        } = self;
        used.hash(h);
        if !*used {
            return;
        }
        target[..*target_len].hash(h);
        len.hash(h);
        data[..*len as usize].hash(h);
        checksum.hash(h);
        tag.hash(h);
        describing[..*describing_len].hash(h);
        kept.hash(h);
    }
}
