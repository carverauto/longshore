// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A self-check of the cache, shipped in the library so that every backend
//! runs the same checks: the simulator from this crate's tests, the ring
//! and the portable backend from `longshore-bench`'s `cache_uring` on a
//! real kernel.
//!
//! [`run_all`] puts a cache in front of the in-tree S3 server on loopback,
//! on one backend, with clients that speak HTTP to it over sockets of
//! their own: a miss filled from the origin, a hit from memory that does
//! not ask it, a range, a write passed on and read back, a stop; and,
//! where the file system takes direct I/O, a block pushed to the disk
//! tier and read back from it. The cache's books are checked after every
//! completion.
//!
//! # Panics
//!
//! This module is test code shipped in the library. A check that fails
//! stops the thread through [`fail`], which unwinds with a message naming
//! the place and the reason, as a failed assertion does. Nothing else in
//! the crate calls into it, so a program that only runs the cache never
//! reaches a panic; it should call `check` only from a test or a
//! self-check such as `cache_uring`.

use core::fmt;
use longshore_common::io::{Io, Limits};

mod cases;
mod front;
mod peer;

/// Stop the running check with `why`. A check is a test: stopping it with
/// a message is how it fails. The message goes to standard error with the
/// place of the call, and the thread unwinds with it.
///
/// # Panics
///
/// Always: it unwinds with the message (`std::panic::resume_unwind`).
#[track_caller]
pub fn fail(why: fmt::Arguments<'_>) -> ! {
    let at = core::panic::Location::caller();
    // A check that fails inside a sealed region may still say why.
    let payload = longshore_common::io::alloc_guard::allow_alloc(|| {
        let msg = format!("{at}: {why}");
        eprintln!("check failed at {msg}");
        Box::new(msg) as Box<dyn core::any::Any + Send>
    });
    std::panic::resume_unwind(payload)
}

/// The value a check needs, or fail naming `what`.
///
/// # Panics
///
/// Through [`fail`], when `value` is an error.
#[track_caller]
pub fn must<V, E: fmt::Debug>(value: Result<V, E>, what: &str) -> V {
    match value {
        Ok(v) => v,
        Err(e) => fail(format_args!("{what}: {e:?}")),
    }
}

/// The value a check needs to be there, or fail naming `what`.
///
/// # Panics
///
/// Through [`fail`], when `value` is `None`.
#[track_caller]
pub fn some<V>(value: Option<V>, what: &str) -> V {
    match value {
        Some(v) => v,
        None => fail(format_args!("{what}: missing")),
    }
}

/// Run every check on backends `make` builds, the disk tier's file under
/// `root` (a directory path ending in `/`, which must exist). Each backend
/// listens on loopback, at ports the kernel picks.
///
/// # Panics
///
/// Through [`fail`], at the first check the backend does not pass, with
/// the place and the reason; a backend that passes every check returns.
pub fn run_all<IO: Io>(make: &mut impl FnMut(Limits) -> IO, root: &str) -> Ran {
    cases::reads_and_a_write(make, root);
    Ran {
        disk: cases::from_disk(make, root),
    }
}

/// What [`run_all`] could check on a backend.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Ran {
    disk: bool,
}

impl Ran {
    /// Whether the disk tier opened its file, so that its check ran. When
    /// it did not, the check was left out, and a message on standard error
    /// said why.
    pub const fn disk(&self) -> bool {
        self.disk
    }
}
