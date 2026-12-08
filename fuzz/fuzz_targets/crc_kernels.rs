// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! Every CRC kernel this machine runs, on any bytes at any alignment and
//! from any state: each gives what the bit-at-a-time reference gives,
//! however the bytes are split between calls. The one-shot functions and
//! the incremental checksums give what the selected kernel gives.
//!
//! The first byte is the alignment, the next twelve the starting states
//! and the next two where to split; the rest are the bytes.

use libfuzzer_sys::fuzz_target;
use longshore_crc::{crc32c, crc64_nvme, kernels, Crc32c, Crc64Nvme};

// The reference the crate's own tests check against, from its source.
#[path = "../../crates/longshore_crc/tests/checksum/reference.rs"]
mod reference;

fuzz_target!(|data: &[u8]| {
    let Some((head, rest)) = data.split_first_chunk::<15>() else {
        return;
    };
    let align = usize::from(head[0] % 64);
    let s64 = u64::from_le_bytes(head[1..9].try_into().unwrap());
    let s32 = u32::from_le_bytes(head[9..13].try_into().unwrap());
    let cut = usize::from(u16::from_le_bytes([head[13], head[14]]));
    // Copied behind `align` bytes, so that the kernel meets the bytes at
    // every offset from a vector's boundary.
    let mut room = vec![0u8; align + rest.len()];
    room[align..].copy_from_slice(rest);
    let bytes = &room[align..];
    let cut = cut.min(bytes.len());
    let (a, b) = bytes.split_at(cut);

    let want64 = reference::crc64_update(s64, bytes);
    let want32 = reference::crc32c_update(s32, bytes);
    for k in kernels::all().iter().filter(|k| k.supported()) {
        let name = k.name();
        assert_eq!(k.crc64_update(s64, bytes), want64, "CRC-64/NVME, {name}");
        assert_eq!(k.crc32c_update(s32, bytes), want32, "CRC-32C, {name}");
        assert_eq!(
            k.crc64_update(k.crc64_update(s64, a), b),
            want64,
            "{name} split"
        );
        assert_eq!(
            k.crc32c_update(k.crc32c_update(s32, a), b),
            want32,
            "{name} split"
        );
    }

    let (mut c64, mut c32) = (Crc64Nvme::new(), Crc32c::new());
    c64.update(a);
    c64.update(b);
    c32.update(a);
    c32.update(b);
    assert_eq!(c64.finish(), reference::crc64_nvme(bytes));
    assert_eq!(c32.finish(), reference::crc32c(bytes));
    assert_eq!(crc64_nvme(bytes), c64.finish());
    assert_eq!(crc32c(bytes), c32.finish());
});
