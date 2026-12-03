// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! One operation in the store's fixed table.

use super::consts::{QUERY_MAX, TARGET_MAX};
use super::exact;
use super::kind::Kind;
use super::state::State;
use super::{Outcome, Said};
use longshore_common::io::BufId;

#[derive(Clone, Copy)]
pub(super) struct Slot {
    pub(super) state: State,
    /// The result, once `state` is `Finished`.
    pub(super) outcome: Outcome,
    pub(super) token: u64,
    pub(super) kind: Kind,
    pub(super) path: [u8; TARGET_MAX],
    pub(super) path_len: usize,
    /// Encoded query of a multipart request, in the sorted order signing
    /// requires. For a copy, the source as its header carries it. Empty
    /// for every other kind.
    pub(super) query: [u8; QUERY_MAX],
    pub(super) query_len: usize,
    pub(super) body: Option<(BufId, u32)>,
    pub(super) response_buf: Option<BufId>,
    pub(super) attempts: u32,
    pub(super) delays: u32,
    /// Times this operation waited for an address without starting an attempt.
    pub(super) address_waits: u32,
    /// Sign with the candidate credentials (the validation request only).
    pub(super) candidate: bool,
    /// A retried conditional store was refused as already existing: this
    /// attempt asks for the stored object's checksum to see whether an
    /// earlier attempt of the same operation is what created it.
    pub(super) comparing: bool,
    /// The most attempts the operation makes: the store's, or one for
    /// options sent once.
    pub(super) attempts_max: u32,
    /// The length of a body that arrives in pieces ([`S3::feed`]), sent
    /// as it is fed.
    pub(super) stream: Option<u64>,
    /// CRC-64/NVME of the body, computed once and reused by every attempt.
    pub(super) crc: Option<u64>,
    /// The caller's SHA-256 of the body, sent instead of a CRC-64/NVME.
    pub(super) sha256: Option<[u8; 32]>,
    /// Set for `put`, `head` and `get`, which end with a [`Report`](crate::report::Report).
    pub(super) exact: Option<exact::Exact>,
    /// What the last answer said beyond its status.
    pub(super) said: Said,
    /// Where it goes, if not to the endpoint: an address, and the host
    /// its connections are kept apart as ([`S3::aim`](super::S3::aim)).
    pub(super) to: Option<(std::net::SocketAddr, u16)>,
    /// Stopped by [`S3::cancel`](super::S3::cancel): what its request
    /// ends with is not looked at, and it is not tried again.
    pub(super) cancelled: bool,
    /// A request of it was handed to the kernel for sending.
    pub(super) sent: bool,
}

impl Slot {
    /// A slot holding nothing.
    pub(super) const FREE: Slot = Slot {
        state: State::Free,
        outcome: Outcome::Erased,
        token: 0,
        kind: Kind::Erase,
        path: [0; TARGET_MAX],
        path_len: 0,
        query: [0; QUERY_MAX],
        query_len: 0,
        body: None,
        response_buf: None,
        attempts: 0,
        attempts_max: 0,
        stream: None,
        delays: 0,
        address_waits: 0,
        candidate: false,
        comparing: false,
        crc: None,
        sha256: None,
        exact: None,
        said: Said::NONE,
        to: None,
        cancelled: false,
        sent: false,
    };
}

/// A slot in a model checker's digest. A free one is written in full when it
/// is taken, so only its being free goes in; a busy one goes in by what it
/// holds, its path and query up to their lengths.
#[cfg(feature = "sim")]
impl longshore_common::sim::digest::Digest for Slot {
    fn digest(&self, d: &mut longshore_common::sim::digest::Digester) {
        let Slot {
            state,
            outcome,
            token,
            kind,
            path,
            path_len,
            query,
            query_len,
            body,
            response_buf,
            attempts,
            delays,
            address_waits,
            candidate,
            comparing,
            attempts_max,
            stream,
            crc,
            sha256,
            exact,
            said,
            to,
            cancelled,
            sent,
        } = self;
        d.add(&state);
        if *state == State::Free {
            return;
        }
        d.add(&(
            outcome,
            token,
            kind,
            &path[..*path_len],
            &query[..*query_len],
        ));
        d.add(&(body, response_buf, attempts, delays, address_waits));
        d.add(&(
            candidate,
            comparing,
            attempts_max,
            stream,
            crc,
            sha256,
            exact,
            said,
            to,
            cancelled,
            sent,
        ));
    }
}
