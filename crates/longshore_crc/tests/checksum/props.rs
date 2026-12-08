// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Property tests (Hegel) and an allocation check for the checksums.

mod reference;

use hegel::generators as gs;
use hegel::TestCase;
use longshore_common::io::alloc_guard::{sealed, Guard};
use longshore_crc::{
    base64, crc32c, crc32c_header_value, crc64_azure_header_value, crc64_header_value, crc64_nvme,
    kernels, Crc32c, Crc64Nvme,
};
use reference::{crc32c as crc32c_reference, crc64_nvme as crc64_nvme_reference};

#[global_allocator]
static ALLOC: Guard = Guard;

/// The selected kernel agrees with an independent bitwise implementation
/// for every input, at every length and alignment.
#[hegel::test]
fn accelerated_matches_bitwise_reference(tc: TestCase) {
    let data = tc.draw(gs::binary().max_size(3000));
    let skip = tc.draw(
        gs::integers::<usize>()
            .min_value(0)
            .max_value(data.len().min(15)),
    );
    let slice = &data[skip..];
    assert_eq!(crc64_nvme(slice), crc64_nvme_reference(slice));
    assert_eq!(crc32c(slice), crc32c_reference(slice));
}

/// Every kernel this machine runs, not only the one selected, gives what
/// the reference gives from any starting state, at any alignment, for
/// lengths across the 4 KiB where some change method, however the bytes
/// are split between two calls.
#[hegel::test]
fn every_kernel_matches_the_reference_from_any_state(tc: TestCase) {
    let data = tc.draw(gs::binary().max_size(9000));
    let align = tc.draw(gs::integers::<usize>().min_value(0).max_value(63));
    let (s64, s32) = (
        tc.draw(gs::integers::<u64>()),
        tc.draw(gs::integers::<u32>()),
    );
    let cut = tc.draw(gs::integers::<usize>().min_value(0).max_value(data.len()));
    let mut room = vec![0u8; align + data.len()];
    room[align..].copy_from_slice(&data);
    let bytes = &room[align..];
    let (a, b) = bytes.split_at(cut);
    let want64 = reference::crc64_update(s64, bytes);
    let want32 = reference::crc32c_update(s32, bytes);
    for k in kernels::all().iter().filter(|k| k.supported()) {
        let name = k.name();
        assert_eq!(k.crc64_update(s64, bytes), want64, "{name}");
        assert_eq!(k.crc32c_update(s32, bytes), want32, "{name}");
        assert_eq!(k.crc64_update(k.crc64_update(s64, a), b), want64, "{name}");
        assert_eq!(
            k.crc32c_update(k.crc32c_update(s32, a), b),
            want32,
            "{name}"
        );
    }
}

/// Splitting the input anywhere does not change the result.
#[hegel::test]
fn incremental_equals_one_shot(tc: TestCase) {
    let data = tc.draw(gs::binary().max_size(700));
    let cut = tc.draw(gs::integers::<usize>().min_value(0).max_value(data.len()));
    let (mut a, mut b) = (Crc64Nvme::new(), Crc32c::new());
    a.update(&data[..cut]);
    a.update(&data[cut..]);
    b.update(&data[..cut]);
    b.update(&data[cut..]);
    assert_eq!((a.finish(), b.finish()), (crc64_nvme(&data), crc32c(&data)));
}

/// Any single flipped bit changes both checksums.
#[hegel::test]
fn a_flipped_bit_is_detected(tc: TestCase) {
    let mut data = tc.draw(gs::binary().min_size(1).max_size(700));
    let (before64, before32) = (crc64_nvme(&data), crc32c(&data));
    let bit = tc.draw(
        gs::integers::<usize>()
            .min_value(0)
            .max_value(data.len() * 8 - 1),
    );
    data[bit / 8] ^= 1 << (bit % 8);
    assert_ne!(crc64_nvme(&data), before64);
    assert_ne!(crc32c(&data), before32);
}

/// A standard base64 decoder, written for the test.
#[cfg(test)]
fn base64_decode(text: &[u8]) -> Vec<u8> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("{:?} is not in the base64 alphabet", c as char),
    };
    let mut out = Vec::new();
    for quad in text.chunks(4) {
        let pad = quad.iter().rev().take_while(|c| **c == b'=').count();
        let bits = quad[..4 - pad]
            .iter()
            .fold(0u32, |acc, c| acc << 6 | u32::from(value(*c)))
            << (6 * pad);
        out.extend_from_slice(&bits.to_be_bytes()[1..4 - pad]);
    }
    out
}

/// Any bytes encode to padded base64 of the standard length, and decode back.
#[hegel::test]
fn base64_round_trips(tc: TestCase) {
    let data = tc.draw(gs::binary().max_size(200));
    let want = data.len().div_ceil(3) * 4;
    let mut out = vec![0xeeu8; want + 3];
    assert_eq!(base64(&data, &mut out), want);
    assert!(out[want..].iter().all(|b| *b == 0xee), "wrote past the end");
    let pad = out[..want].iter().filter(|c| **c == b'=').count();
    assert_eq!(pad, (3 - data.len() % 3) % 3);
    assert_eq!(base64_decode(&out[..want]), data);
}

/// Each header value is the checksum's bytes in base64, in the order its
/// store reads them.
#[hegel::test]
fn header_values_decode_to_the_checksum(tc: TestCase) {
    let (c64, c32) = (
        tc.draw(gs::integers::<u64>()),
        tc.draw(gs::integers::<u32>()),
    );
    assert_eq!(base64_decode(&crc64_header_value(c64)), c64.to_be_bytes());
    assert_eq!(
        base64_decode(&crc64_azure_header_value(c64)),
        c64.to_le_bytes()
    );
    assert_eq!(base64_decode(&crc32c_header_value(c32)), c32.to_be_bytes());
}

#[test]
fn large_buffers_match_the_reference() {
    // Long enough to exercise every folding path of the accelerated code.
    let data: Vec<u8> = (0..1_000_003u32)
        .map(|i| i.wrapping_mul(2654435761).to_le_bytes()[1])
        .collect();
    assert_eq!(crc64_nvme(&data), crc64_nvme_reference(&data));
    assert_eq!(crc32c(&data), crc32c_reference(&data));
}

#[test]
fn checksumming_does_not_allocate() {
    let data = vec![0xa5u8; 1 << 20];
    let mut out = [0u8; 16];
    let r = sealed(|| {
        let mut d = Crc64Nvme::new();
        d.update(&data[..1000]);
        d.update(&data[1000..]);
        let n = base64(&d.finish().to_be_bytes(), &mut out);
        (d.finish(), crc32c(&data), n)
    });
    assert_eq!((r.0, r.2), (crc64_nvme(&data), 12));
    assert_eq!(r.1, crc32c_reference(&data));
}
