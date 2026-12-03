// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `SIGTERM` and `SIGINT`, taken by one thread: blocked in every thread
//! before any is started, and waited for with `sigwait`. Nothing runs in
//! a signal handler.

/// `SIGINT`, the same on Linux and macOS.
pub const SIGINT: i32 = 2;
/// `SIGTERM`, the same on Linux and macOS.
pub const SIGTERM: i32 = 15;

/// Room for a `sigset_t` on either: 128 bytes on Linux, 4 on macOS.
type SigSet = [u64; 16];

#[cfg(target_os = "linux")]
const SIG_BLOCK: i32 = 0;
#[cfg(target_os = "macos")]
const SIG_BLOCK: i32 = 1;

#[cfg(any(target_os = "linux", target_os = "macos"))]
extern "C" {
    fn sigemptyset(set: *mut SigSet) -> i32;
    fn sigaddset(set: *mut SigSet, sig: i32) -> i32;
    fn pthread_sigmask(how: i32, set: *const SigSet, old: *mut SigSet) -> i32;
    fn sigwait(set: *const SigSet, sig: *mut i32) -> i32;
}

/// The set of the signals the program takes.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn set() -> SigSet {
    let mut set: SigSet = [0; 16];
    // SAFETY: `set` is at least as long as a `sigset_t`.
    unsafe {
        let _: i32 = sigemptyset(&raw mut set);
        let _: i32 = sigaddset(&raw mut set, SIGINT);
        let _: i32 = sigaddset(&raw mut set, SIGTERM);
    }
    set
}

/// Block the signals in this thread, and so in every thread it starts
/// from here: call before starting any.
pub fn block() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let set = set();
        // SAFETY: both sets are as long as a `sigset_t`.
        let _: i32 = unsafe { pthread_sigmask(SIG_BLOCK, &raw const set, std::ptr::null_mut()) };
    }
}

/// Wait for one of the signals: which.
#[must_use]
pub fn wait() -> i32 {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let set = set();
        let mut sig = 0;
        // SAFETY: the set is as long as a `sigset_t`, `sig` an `int`.
        let rc = unsafe { sigwait(&raw const set, &raw mut sig) };
        if rc == 0 {
            return sig;
        }
    }
    SIGTERM
}
