// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The origins: an S3 store each, the bucket name a client reaches it
//! by, and their driving from the cache's loop.

use crate::cache::Cache;
use crate::fill::Parts;
use crate::relay::RELAYED;
use longshore_common::io::Io;
use longshore_s3::s3::S3;

/// The longest name of a bucket.
const BUCKET_MOST: usize = 63;

/// An origin of a cache: the store it fills from, and the name of the
/// bucket a client asks the cache for to read from it.
pub struct Origin {
    pub(crate) bucket: Box<[u8]>,
    pub(crate) s3: S3,
}

impl Origin {
    /// The origin `s3`, which clients reach as bucket `bucket`: by the
    /// path (`/bucket/key`) or by the host (`bucket.<anything>`). The
    /// store is configured from [`crate::CacheConfig::origin_client`]
    /// and [`crate::CacheConfig::origin_requests`], and started
    /// ([`S3::start`]) by the program before the cache is driven.
    #[must_use]
    pub fn new(bucket: &str, s3: S3) -> Origin {
        Origin {
            bucket: bucket.as_bytes().into(),
            s3,
        }
    }

    /// Whether the bucket's name is one S3 gives: 3 to 63 bytes of lower
    /// case letters, digits, dots and hyphens.
    pub(crate) fn named_well(&self) -> bool {
        let b = &self.bucket;
        let fine =
            |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'.' || *c == b'-';
        (3..=BUCKET_MOST).contains(&b.len()) && b.iter().all(fine)
    }
}

impl Cache {
    /// The origin a client names by `bucket`.
    pub(crate) fn origin_of(buckets: &[Box<[u8]>], bucket: &[u8]) -> Option<u16> {
        let at = buckets.iter().position(|b| **b == *bucket)?;
        u16::try_from(at).ok()
    }

    /// Tell the origins' stores the time, if a tick is due.
    pub(crate) fn tick_origins<IO: Io>(&mut self, io: &mut IO, now_ns: u64) {
        if now_ns < self.next_tick {
            return;
        }
        for s3 in self.origins.iter_mut() {
            s3.tick(io);
        }
        self.next_tick = now_ns.saturating_add(self.cfg.sizes.tick_ns);
    }

    /// Hand every operation of the origins' stores that ended to the
    /// call relayed that it is, or to the fills, and their answers to the
    /// requests that wait.
    pub(crate) fn origins_done<IO: Io>(&mut self, io: &mut IO) {
        for n in 0..self.origins.len() {
            while let Some(done) = self.origins[n].poll() {
                let relayed = done.token().checked_sub(RELAYED);
                let slot = relayed.and_then(|i| usize::try_from(i).ok());
                let at = slot.filter(|i| self.conns.get(*i).is_some_and(|c| c.write.relaying));
                if let Some(i) = at.filter(|i| usize::from(self.conns[*i].write.origin) == n) {
                    let said = self.origins[n].said();
                    self.take_said(io, i, n);
                    self.relayed(io, i, &done.outcome(), &said);
                    continue;
                }
                let mut on = Parts::new(io, &mut self.x, &mut self.store, &mut self.origins);
                if !self.fills.on_done(&mut on, done) {
                    self.counts.stray += 1;
                }
                self.fill_answers(io);
            }
        }
    }

    /// Whether an origin's store has an operation in progress.
    pub(crate) fn origins_busy(&self) -> bool {
        self.origins.iter().any(|s3| s3.in_progress() > 0)
    }
}
