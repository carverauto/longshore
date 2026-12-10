// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! S3 and S3-compatible object stores: `store`, `store_no_clobber`, `fetch`
//! and `erase` with SigV4 head signing and internal retries, and `put`,
//! `head` and `get`, which report what the store answered.
//!
//! Each operation takes a slot from a fixed table. An attempt is one signed
//! HTTP request; its outcome is classified and the operation is retried,
//! delayed, or finished. The caller sees only a final [`Outcome`].
//!
//! Bodies are never hashed: PUT declares `UNSIGNED-PAYLOAD`, so signing cost
//! does not depend on object size.

use crate::creds::Credentials;
use crate::multipart::{self, PartTag, UploadId, PART_NUMBER_MAX};
use crate::options::{Options, OPTIONS_BYTES, OPTIONS_MAX, PREFIX_MAX};
use crate::report::Report;
use crate::retry::{classify, Class, STATUS_PRECONDITION_FAILED};
use crate::sigv4::{self, authorization, uri_encode, EMPTY_SHA256, UNSIGNED_PAYLOAD};
use crate::stat::Stat;
use crate::time::{amz_date, parse_http_date};
use longshore_common::diag::Count;
use longshore_common::io::{BufId, Completion, Io, Op, Token};
use longshore_http_client::client::{self, Client, Error, Handled, Request};
use std::net::SocketAddr;

/// A store: its configuration, its connections, and the operations in progress
/// on it.
pub struct S3 {
    /// What every request path starts with: empty, or `/bucket` when the
    /// bucket is addressed in the path.
    root: String,
    cfg: Config,
    client: Client,
    /// `requests_max` slots for callers, plus one for credential validation.
    slots: Box<[Slot]>,
    /// The caller's headers for the operation in each slot. Kept beside
    /// the slots, which are copied whole as an attempt is made.
    options: Box<[Options]>,
    /// The head of each slot's last answer, and the polled operation's.
    captures: capture::Captures,
    /// The credentials in use are `creds[active]`; the other entry holds a
    /// candidate while it is being validated.
    creds: [Credentials; 2],
    active: usize,
    provider: Provider,
    /// Connections use TLS.
    secure: bool,
    credential_rotations: Count,
    credential_failures: Count,
    store_comparisons: Count,
    small_segment_retired: Count,
    /// The resolver's cycle count when its answer was last acted on.
    resolver_cycles: u64,
    /// What the last answer to the operation `poll` last returned said.
    said: Said,
    /// Where the next operation submitted goes, if not to the endpoint
    /// ([`S3::aim`]).
    aimed: Option<(SocketAddr, u16)>,
}

impl S3 {
    /// End the operation in slot `i` with `outcome`.
    fn finish(&mut self, i: usize, outcome: &Outcome) {
        self.slots[i].outcome = *outcome;
        self.slots[i].state = State::Finished;
    }
}

mod attempt;
mod cancel;
mod capture;
mod checksum;
mod config;
mod consts;
#[cfg(feature = "sim")]
#[path = "s3/digest.rs"]
mod digest;
mod exact;
mod exact_with;
mod fatal;
mod forward;
mod get_part;
mod head;
mod kind;
mod multipart_ops;
mod object_lock;
mod object_ops;
mod outcome;
mod provider;
mod rotation;
mod said_head;
mod slot;
mod state;
mod submit;
mod types;
pub use forward::{Forward, Method};
pub use said_head::{SaidBody, SaidHead, SaidHeaders};
pub use types::*;

pub(crate) use config::{ATTEMPTS_MAX_DEFAULT, BACKOFF_MAX_NS_DEFAULT, BACKOFF_NS_DEFAULT};
use consts::{
    AUTH_MAX, CHECKSUM_HEADER, LIST_DELIMITER_ENCODED_MAX, LIST_VALUE_ENCODED_MAX, NO_OPTIONS,
    PATH_MAX, QUERY_MAX,
};
pub use consts::{BUCKET_MAX, CREDENTIALS_FILE_MAX, KEY_ENCODED_MAX, LIST_TOKEN_ENCODED_MAX};
use kind::Kind;
pub(crate) use object_ops::ip_literal_authority;
use provider::Provider;
use slot::Slot;
use state::State;

impl S3 {
    /// A store as `cfg` describes it. Allocates everything the store will use.
    /// Panics if `cfg` allows no attempts or no requests, its region is longer
    /// than 64 bytes, or its bucket in the path is not a bucket name.
    pub fn new(cfg: Config) -> S3 {
        assert!(cfg.attempts_max >= 1 && cfg.requests_max >= 1);
        // The signature's fixed buffers hold a region of this length with room to spare.
        assert!(cfg.region.len() <= 64, "region is longer than 64 bytes");
        // What every request path starts with: nothing, or "/bucket".
        let root = match &cfg.bucket_in_path {
            Some(bucket) => {
                let valid = (3..=BUCKET_MAX).contains(&bucket.len())
                    && bucket.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.'
                    });
                assert!(valid, "bucket_in_path is not a bucket name: {bucket:?}");
                format!("/{bucket}")
            }
            None => String::new(),
        };
        // Only the TLS build takes its setup out of `cfg`.
        #[cfg(feature = "tls-core")]
        let mut cfg = cfg;
        #[cfg(feature = "tls-core")]
        let (secure, client) = (
            cfg.tls.is_some(),
            match cfg.tls.take() {
                Some((setup, first_buf)) => Client::with_tls(cfg.http, setup, first_buf),
                None => Client::new(cfg.http),
            },
        );
        #[cfg(not(feature = "tls-core"))]
        let (secure, client) = (false, Client::new(cfg.http));
        let creds = [cfg.credentials; 2];
        let slots = cfg.requests_max as usize + 1;
        let capture = cfg.head_capture.unwrap_or(cfg.http.head_max()) as usize;
        S3 {
            root,
            client,
            slots: vec![Slot::FREE; slots].into_boxed_slice(),
            options: vec![Options::new(); slots].into_boxed_slice(),
            captures: capture::Captures::new(slots, capture),
            creds,
            secure,
            active: 0,
            provider: Provider::Idle { at: 0 },
            credential_rotations: Count::ZERO,
            credential_failures: Count::ZERO,
            store_comparisons: Count::ZERO,
            small_segment_retired: Count::ZERO,
            resolver_cycles: 0,
            said: Said::NONE,
            aimed: None,
            cfg,
        }
    }

    /// Send the next operation submitted to `to`'s address rather than the
    /// endpoint, its connections kept apart from others' as host `to.1`
    /// (0 is the endpoint's): a shard of a cache, among many one store
    /// reaches. `None` selects the endpoint. A rejected submission still
    /// consumes the aim. Every attempt of an accepted operation uses that
    /// target. Background credential validation uses the endpoint and
    /// leaves the aim pending.
    pub fn aim(&mut self, to: Option<(SocketAddr, u16)>) {
        self.aimed = to;
    }

    /// Start background work (name resolution). Call once.
    pub fn start<IO: Io>(&mut self, io: &mut IO) {
        if let Endpoint::Resolved(r) = &mut self.cfg.endpoint {
            r.start(io);
        }
        if let Some(f) = self.cfg.credentials_file {
            self.provider = Provider::Idle {
                at: io.now_ns() + f.reread_ns,
            };
        }
    }

    /// Access key of the credentials currently in use.
    pub fn access_key(&self) -> &str {
        self.creds[self.active].access_key()
    }

    /// True when the endpoint address is known.
    pub fn ready(&self) -> bool {
        match &self.cfg.endpoint {
            Endpoint::Fixed(_) => true,
            Endpoint::Resolved(r) => r.ready(),
        }
    }

    /// Turn the preference for addresses with large TCP segments on or off
    /// while the store runs. `Some(keep)` has the I/O backend measure each
    /// new connection, and the resolver hand out the large-segment
    /// addresses, keeping at least `keep` of them in use. `None` turns both
    /// off. Turning it on replaces each open connection the next time it
    /// would be reused, if it was never measured or measured small, so the
    /// change takes hold within about one request per connection. With a
    /// fixed endpoint there is nothing to choose between and this does
    /// nothing.
    pub fn prefer_large_segments<IO: Io>(&mut self, io: &mut IO, keep: Option<usize>) {
        if let Endpoint::Resolved(r) = &mut self.cfg.endpoint {
            io.measure_segment_sizes(keep.is_some());
            r.set_prefer_large_segments(keep);
            if keep.is_some() {
                let _: u32 = self.client.retire_unmeasured(0);
                let floor = r.segment_floor(0);
                self.small_segment_retired += u64::from(self.client.retire_below(0, floor));
            }
        }
    }

    /// Times new credentials were validated and adopted.
    #[inline]
    #[must_use]
    pub const fn credential_rotations(&self) -> u64 {
        self.credential_rotations.get()
    }

    /// Times the file could not be read or parsed, or its credentials were refused.
    #[inline]
    #[must_use]
    pub const fn credential_failures(&self) -> u64 {
        self.credential_failures.get()
    }

    /// Times a retried conditional store was refused and the stored object's
    /// checksum was fetched to decide whose object it is.
    #[inline]
    #[must_use]
    pub const fn store_comparisons(&self) -> u64 {
        self.store_comparisons.get()
    }

    /// Connections retired because their address's segment size ranked too
    /// small, when the resolver prefers large segments.
    #[inline]
    #[must_use]
    pub const fn small_segment_retired(&self) -> u64 {
        self.small_segment_retired.get()
    }

    /// HTTP connections opened so far.
    pub fn connects(&self) -> u64 {
        self.client.connects()
    }

    /// The longest response body an operation receives into the buffer
    /// its caller names: the HTTP client's buffer size. A longer body ends
    /// the operation, and nothing is written past this many bytes; the
    /// store is told no other length of the buffer, so one handed to
    /// [`S3::get`] or [`S3::fetch`] holds at least this many.
    pub fn buffer_size(&self) -> u32 {
        self.cfg.http.buffer_size()
    }

    /// Operations not yet collected.
    pub fn in_progress(&self) -> usize {
        self.slots[..self.cfg.requests_max as usize]
            .iter()
            .filter(|s| s.state != State::Free)
            .count()
    }

    /// Collect one finished operation, if any.
    pub fn poll(&mut self) -> Option<Done> {
        let i = self.slots[..self.cfg.requests_max as usize]
            .iter()
            .position(|s| s.state == State::Finished)?;
        self.captures.polled(i);
        let s = &mut self.slots[i];
        s.state = State::Free;
        self.said = core::mem::replace(&mut s.said, Said::NONE);
        Some(Done {
            token: s.token,
            outcome: s.outcome,
            attempts: s.attempts,
            sent: s.sent,
        })
    }

    /// What the last answer to the operation [`S3::poll`] last returned
    /// said beyond its outcome: the code of an error document, and the
    /// ETag of a completion's or a copy's result. Ask before polling
    /// again.
    #[must_use]
    pub const fn said(&self) -> Said {
        self.said
    }

    /// The head of the last answer to the operation [`S3::poll`] last
    /// returned, every header line as received and in order, and its body
    /// where it was kept: for a caller that passes a store's answer on
    /// whole. Kept when each attempt ends, in room allocated with the
    /// store ([`Config::with_head_capture`]). Ask before polling again.
    #[must_use]
    pub fn said_head(&self) -> SaidHead<'_> {
        self.captures.said()
    }

    fn wait<IO: Io>(&mut self, io: &mut IO, i: usize, ns: u64) {
        self.slots[i].state = State::Waiting {
            until: io.now_ns().saturating_add(ns),
        };
    }

    /// Feed a completion. Returns false if it belongs to neither the HTTP
    /// client nor the resolver.
    pub fn on_completion<IO: Io>(&mut self, io: &mut IO, c: Completion) -> bool {
        if let Some(f) = self
            .cfg
            .credentials_file
            .filter(|f| f.token == c.token().get())
        {
            if self.provider == Provider::Reading {
                self.on_credentials_read(io, &f, c.result());
            }
            return true;
        }
        if let Endpoint::Resolved(r) = &mut self.cfg.endpoint {
            if r.on_completion(io, c) {
                // A new answer: replace connections it ranks too small, and
                // open one to each address worth measuring.
                if r.cycles() != self.resolver_cycles {
                    self.resolver_cycles = r.cycles();
                    let floor = r.segment_floor(0);
                    self.small_segment_retired += u64::from(self.client.retire_below(0, floor));
                    let _: u32 = self.client.retire_some(0, r.probes_wanted(0) as u32);
                }
                return true;
            }
        }
        let handled = self.client.on_completion(io, c);
        // An address that cannot be connected to: let the resolver move to
        // the other family if the name has one.
        if let Some(addr) = self.client.take_connect_failure() {
            if let Endpoint::Resolved(r) = &mut self.cfg.endpoint {
                r.connect_failed(0, addr.ip());
            }
        }
        // A measured connection: tell the resolver its address's segment
        // size, and stop reusing connections it now ranks too small.
        if let Some((addr, segment)) = self.client.take_connected() {
            if let Endpoint::Resolved(r) = &mut self.cfg.endpoint {
                let floor = r.connected(0, addr.ip(), segment);
                self.small_segment_retired += u64::from(self.client.retire_below(0, floor));
            }
        }
        match handled {
            Handled::NotMine => false,
            Handled::Pending => true,
            Handled::Done(d) => {
                self.on_attempt_done(io, d.token() as usize, d.result(), d.sent());
                self.check_validation(io);
                true
            }
        }
    }

    /// Enforce request timeouts and start attempts whose wait has elapsed.
    /// Call at a fixed period.
    pub fn tick<IO: Io>(&mut self, io: &mut IO) {
        self.client.tick(io);
        let now = io.now_ns();
        if let (Some(f), Provider::Idle { at }) = (self.cfg.credentials_file, self.provider) {
            if now >= at {
                self.provider = Provider::Reading;
                let len = self.credentials_read_len();
                #[expect(
                    clippy::expect_used,
                    reason = "Limits::ops_max leaves the credentials read a slot, and only one is in flight"
                )]
                io.submit(
                    Token::new(f.token),
                    Op::ReadFile {
                        file: f.file,
                        buf: f.buf,
                        off: 0,
                        len,
                    },
                )
                .expect("Limits::ops_max must leave a slot for the credentials read");
            }
        }
        self.check_validation(io);
        self.expire(io, now);
        for i in 0..self.slots.len() {
            if matches!(self.slots[i].state, State::Waiting { until } if now >= until) {
                self.attempt(io, i);
            }
        }
    }
}
