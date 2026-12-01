// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Who may ask the cache for what: the one place a request is
//! authorized.
//!
//! A cache verifies each request's signature with its own key table
//! ([`Keys`]) and asks the table whether the key may read or write the
//! object, before anything of the object is looked up. A cache given no
//! table refuses every request 403; one told to trust its clients
//! ([`Cache::trusting`]) verifies nothing.

use crate::cache::Cache;
use crate::keys::{self, Keys};
use crate::refusal::Refusal;
use crate::request::{Kind, Request};
use longshore_http_client::head::RequestHead;

/// How a cache authorizes its requests.
pub(crate) enum Access {
    /// It has no key table: every request is refused.
    Nobody,
    /// By its key table.
    Keys(Box<Keys>),
    /// It verifies nothing: every request is allowed.
    Everybody,
}

impl Cache {
    /// Verify every request with `keys`: a request is served only if it
    /// is signed with a key of the table, within 15 minutes of the
    /// backend's clock, and the key is allowed the object. The cache
    /// drives the table's rereads of its file.
    #[must_use]
    pub fn with_keys(mut self, keys: Keys) -> Cache {
        self.access = Access::Keys(Box::new(keys));
        self
    }

    /// Verify nothing and serve every request, signed or not: for a
    /// cache whose every client is trusted, such as one on a private
    /// network, and for tests. A cache given neither this nor a key
    /// table refuses every request 403.
    #[must_use]
    pub fn trusting(mut self) -> Cache {
        self.access = Access::Everybody;
        self
    }

    /// The key table the cache verifies requests with, if it has one.
    #[must_use]
    pub fn keys(&self) -> Option<&Keys> {
        match &self.access {
            Access::Keys(keys) => Some(keys),
            Access::Nobody | Access::Everybody => None,
        }
    }

    /// Whether the request of `head`, parsed from `buf`, is signed with a
    /// key the cache knows at `now_secs`, if it verifies requests: for a
    /// call no bucket or key names.
    pub(crate) fn signed(&self, (head, buf): (&RequestHead, &[u8]), now_secs: u64) -> bool {
        match &self.access {
            Access::Everybody => true,
            Access::Nobody => false,
            Access::Keys(keys) => keys.verify(head, buf, now_secs).is_ok(),
        }
    }

    /// Whether the cache reads the clock to authorize a request.
    pub(crate) const fn verifies(&self) -> bool {
        matches!(self.access, Access::Keys(_))
    }

    /// Whether `request` of `head`, parsed from `buf`, whose key is
    /// `key` (a listing's: the prefix it asks for), is allowed at
    /// `now_secs` (the backend's `unix_secs`), and a copy's `source`
    /// may be read: the one place a request is authorized. The refusal
    /// to answer if not.
    pub(crate) fn authorize(
        &self,
        (head, buf): (&RequestHead, &[u8]),
        request: &Request,
        (key, source): (&[u8], Option<&[u8]>),
        now_secs: u64,
    ) -> Result<(), Refusal> {
        let keys = match &self.access {
            Access::Everybody => return Ok(()),
            Access::Nobody => return Err(Refusal::Denied),
            Access::Keys(keys) => keys,
        };
        let signer = keys.verify(head, buf, now_secs).map_err(|why| match why {
            keys::Refusal::Denied => Refusal::Denied,
            keys::Refusal::NotServed => Refusal::NotImplemented,
        })?;
        let write = !matches!(
            request.kind,
            Kind::GetObject | Kind::HeadObject | Kind::ListV2
        );
        let origin = request.target.origin;
        let readable = source.is_none_or(|source| keys.allows(signer, origin, source, false));
        if keys.allows(signer, origin, key, write) && readable {
            Ok(())
        } else {
            Err(Refusal::Denied)
        }
    }
}
