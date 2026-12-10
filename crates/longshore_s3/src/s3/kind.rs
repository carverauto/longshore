// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What an operation asks of the store.

#[derive(Clone, Copy, PartialEq, Debug, Hash)]
pub(super) enum Kind {
    Store {
        no_clobber: bool,
    },
    Fetch {
        range: Option<(u64, u64)>,
    },
    Erase,
    List,
    /// Begin a multipart upload, asking for whole-object checksums if set.
    Begin {
        checksums: bool,
    },
    /// Store one part; its number is in the slot's query.
    Part,
    Complete,
    Abort,
    /// Ask about an object without fetching it.
    Stat,
    /// Copy inside the store; the source is in the slot's query field.
    Copy,
    /// Erase the keys named in the body.
    EraseMany,
    /// A caller's request sent on as it came: its method; its target,
    /// query and all, is the slot's path.
    Forward {
        method: super::forward::Method,
    },
    /// Read the bucket's Object Lock configuration (`GET /?object-lock`).
    GetObjectLockConfiguration,
    /// Set the bucket's Object Lock configuration (`PUT /?object-lock`).
    PutObjectLockConfiguration,
    /// Read an object version's retention (`GET /<key>?retention`).
    GetObjectRetention,
    /// Set an object version's retention (`PUT /<key>?retention`).
    PutObjectRetention {
        bypass_governance: bool,
    },
    /// Read an object version's legal hold (`GET /<key>?legal-hold`).
    GetObjectLegalHold,
    /// Set an object version's legal hold (`PUT /<key>?legal-hold`).
    PutObjectLegalHold,
    /// Delete an object or version, reporting the exact store answer.
    EraseVersion {
        bypass_governance: bool,
    },
}

impl Kind {
    /// The request carries the caller's bytes as an object or part of one.
    pub(super) fn stores_bytes(self) -> bool {
        matches!(self, Kind::Store { .. } | Kind::Part)
    }
}
