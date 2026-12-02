// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What tells a start of the program from another, for the disk tier's
//! log (`longshore_s3_cache::store::DiskFiles::with_log`): which boot of the
//! machine this is, and 16 random bytes for this run.

use std::io::Read;

/// This boot of the machine: Linux's boot id, or on macOS the time it
/// booted. Zeros if neither can be read, which makes every start a new
/// boot: the tier starts cold, never wrong.
#[must_use]
pub fn boot_id() -> [u8; 16] {
    let mut id = [0u8; 16];
    #[cfg(target_os = "linux")]
    if let Ok(text) = std::fs::read_to_string("/proc/sys/kernel/random/boot_id") {
        let hex: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
        for (k, pair) in hex.chunks(2).take(16).enumerate() {
            let digit = |c: u8| (c as char).to_digit(16).unwrap_or(0) as u8;
            id[k] = digit(pair[0]) << 4 | pair.get(1).map_or(0, |c| digit(*c));
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(secs) = macos::boot_secs() {
        id[..8].copy_from_slice(&secs.to_le_bytes());
    }
    id
}

/// 16 bytes from the system's random source; the time and the process's
/// id if it cannot be read.
#[must_use]
pub fn run_id() -> [u8; 16] {
    let mut id = [0u8; 16];
    let read = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut id));
    if read.is_err() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        id[..8].copy_from_slice(&(now as u64).to_le_bytes());
        id[8..12].copy_from_slice(&std::process::id().to_le_bytes());
    }
    id
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;

    extern "C" {
        fn sysctlbyname(
            name: *const u8,
            old: *mut c_void,
            old_len: *mut usize,
            new: *const c_void,
            new_len: usize,
        ) -> i32;
    }

    /// The second the machine booted, from `kern.boottime`.
    pub(super) fn boot_secs() -> Option<u64> {
        // A `timeval`: seconds, then microseconds.
        let mut tv = [0i64; 2];
        let mut len = std::mem::size_of_val(&tv);
        let name = b"kern.boottime\0";
        // SAFETY: the name is NUL-ended, and `tv` is as long as `len` says.
        let rc = unsafe {
            sysctlbyname(
                name.as_ptr(),
                tv.as_mut_ptr().cast(),
                &raw mut len,
                std::ptr::null(),
                0,
            )
        };
        (rc == 0).then(|| tv[0].cast_unsigned())
    }
}
