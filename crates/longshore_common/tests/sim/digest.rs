// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The simulator's digest: equal for states that will behave alike however
//! they were reached, different when anything that changes what happens
//! next differs, and blind to what only records the way there.

use longshore_common::io::{BufId, Completions, FileSlot, Io, Limits, Op, OpenFlags, Sock, Token};
use longshore_common::sim::choose::{Chooser, Script};
use longshore_common::sim::digest::{digest_of, Digester};
use longshore_common::sim::{DiskConfig, Faults, SimIo};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

const LIMITS: Limits = Limits::BASE
    .with_sockets_max(5)
    .with_buffers(3)
    .with_buffer_size(4096)
    .with_ops_max(4);
const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 443);
const LISTENER: Sock = Sock::new(0);
/// The accepted end.
const B: Sock = Sock::new(1);
/// The connecting end.
const A: Sock = Sock::new(2);
const TX: BufId = BufId::new(0);
const RX: BufId = BufId::new(1);

/// Submit `ops` and tick until each has completed.
#[cfg(test)]
fn run(io: &mut SimIo, ops: &[(u64, Op)]) {
    let mut out = Completions::new(8);
    for (t, op) in ops {
        io.submit(Token::new(*t), *op).unwrap();
    }
    let mut done = 0;
    while done < ops.len() {
        io.tick(true, &mut out).unwrap();
        while let Some(c) = out.pop() {
            assert!(c.result() >= 0, "{c:?}");
            done += 1;
        }
    }
}

/// A simulator with `A` connected to `B`.
#[cfg(test)]
fn connected(chooser: Chooser) -> SimIo {
    let mut io = SimIo::with_chooser(LIMITS, 1, Faults::NONE, chooser);
    let _: SocketAddr = io.listen(LISTENER, ADDR).unwrap();
    let accept = Op::Accept {
        listener: LISTENER,
        sock: B,
    };
    let connect = Op::Connect {
        sock: A,
        addr: ADDR,
    };
    run(&mut io, &[(1, accept), (2, connect)]);
    io
}

/// Send `bytes` from `A` and leave them waiting at `B`. The send buffer is
/// cleared afterwards, so that only what waits at `B` holds the bytes.
#[cfg(test)]
fn send(io: &mut SimIo, bytes: &[u8]) {
    io.buf(TX)[..bytes.len()].copy_from_slice(bytes);
    let send = Op::Send {
        sock: A,
        buf: TX,
        off: 0,
        len: bytes.len() as u32,
        zero_copy: false,
    };
    run(io, &[(3, send)]);
    io.buf(TX).fill(0);
}

/// Receive everything waiting at `B`, then clear the receive buffer.
#[cfg(test)]
fn receive(io: &mut SimIo, len: u32) {
    let recv = Op::Recv {
        sock: B,
        buf: RX,
        off: 0,
        len,
    };
    run(io, &[(4, recv)]);
    io.buf(RX).fill(0);
}

#[cfg(test)]
fn seeded() -> SimIo {
    connected(Chooser::seeded(1))
}

#[cfg(test)]
fn pattern(flip: Option<usize>) -> Vec<u8> {
    let mut bytes: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
    if let Some(at) = flip {
        bytes[at] ^= 1;
    }
    bytes
}

#[test]
fn the_same_run_gives_the_same_digest() {
    let (mut a, mut b) = (seeded(), seeded());
    assert_eq!(digest_of(&a), digest_of(&b));
    send(&mut a, &pattern(None));
    send(&mut b, &pattern(None));
    assert_eq!(digest_of(&a), digest_of(&b));
}

#[test]
fn one_byte_waiting_to_be_received_changes_the_digest() {
    let (mut a, mut b) = (seeded(), seeded());
    send(&mut a, &pattern(None));
    send(&mut b, &pattern(Some(500)));
    assert_eq!(
        a.trace_hash(),
        b.trace_hash(),
        "the runs differ only in a byte"
    );
    assert_ne!(digest_of(&a), digest_of(&b));
}

#[test]
fn one_byte_in_a_buffer_changes_the_digest() {
    let (a, mut b) = (seeded(), seeded());
    b.buf(TX)[4095] = 1;
    assert_ne!(digest_of(&a), digest_of(&b));
}

#[test]
fn bytes_already_received_do_not_count() {
    let (mut a, mut b) = (seeded(), seeded());
    send(&mut a, &pattern(None));
    send(&mut b, &pattern(Some(500)));
    receive(&mut a, 1000);
    receive(&mut b, 1000);
    assert_eq!(
        digest_of(&a),
        digest_of(&b),
        "what is left in the receive queue of bytes already taken is never read"
    );
}

#[test]
fn time_counts() {
    let (a, mut b) = (seeded(), seeded());
    let mut out = Completions::new(8);
    b.tick(false, &mut out).unwrap();
    assert_ne!(digest_of(&a), digest_of(&b));
}

/// The second connection: `D` accepted from `C`.
const D: Sock = Sock::new(3);
const C: Sock = Sock::new(4);

/// Two connections, then a send on each completing in one tick, delivered
/// in the order `pick` chooses: the trace hash and the digest after it.
#[cfg(test)]
fn two_sends_delivered(pick: u16) -> (u64, u128) {
    let build = |answers: &[u16]| {
        let mut io = connected(Chooser::scripted(Script::new(answers, 0)));
        let accept = Op::Accept {
            listener: LISTENER,
            sock: D,
        };
        let connect = Op::Connect {
            sock: C,
            addr: ADDR,
        };
        run(&mut io, &[(5, accept), (6, connect)]);
        io
    };
    // How many decisions setting up asks, all answered 0.
    let setup = build(&[0; 256]).chooser().script().unwrap().used();
    let mut answers = vec![0; setup];
    answers.push(pick);
    let mut io = build(&answers);
    io.buf(TX)[..8].copy_from_slice(b"one send");
    let send = |sock| Op::Send {
        sock,
        buf: TX,
        off: 0,
        len: 8,
        zero_copy: false,
    };
    io.submit(Token::new(7), send(A)).unwrap();
    io.submit(Token::new(8), send(C)).unwrap();
    let mut out = Completions::new(8);
    io.tick(true, &mut out).unwrap();
    let mut order = vec![];
    while let Some(c) = out.pop() {
        assert_eq!(c.result(), 8);
        order.push(c.token().get());
    }
    order.sort_unstable();
    assert_eq!(order, [7, 8], "both sends completed in the one tick");
    let s = io.chooser().script().unwrap();
    assert_eq!(s.used(), setup + 1, "the order was asked, and nothing else");
    assert!(!s.overrun());
    (io.trace_hash(), digest_of(&io))
}

#[test]
fn the_same_state_by_two_orders_of_completions_gives_the_same_digest() {
    let (trace_a, digest_a) = two_sends_delivered(0);
    let (trace_b, digest_b) = two_sends_delivered(1);
    assert_ne!(
        trace_a, trace_b,
        "the two runs delivered in different orders"
    );
    assert_eq!(digest_a, digest_b);
}

#[test]
fn a_scripts_place_in_its_list_does_not_count_but_its_budget_does() {
    let digest = |answers: &[u16], budget| {
        digest_of(&SimIo::with_chooser(
            LIMITS,
            1,
            Faults::NONE,
            Chooser::scripted(Script::new(answers, budget)),
        ))
    };
    assert_eq!(digest(&[], 2), digest(&[1, 0, 1], 2));
    assert_ne!(digest(&[], 2), digest(&[], 1));
}

#[test]
fn a_seeded_choosers_place_in_its_sequence_counts() {
    let digest = |seed| digest_of(&SimIo::new(LIMITS, seed, Faults::NONE));
    assert_eq!(digest(5), digest(5));
    assert_ne!(digest(5), digest(6));
}

#[test]
fn the_digester_tells_lengths_and_orders_apart() {
    let of = |parts: &[&[u8]]| {
        let mut d = Digester::new();
        for p in parts {
            d.add(*p);
        }
        d.digest()
    };
    assert_eq!(of(&[b"abc"]), of(&[b"abc"]));
    assert_ne!(of(&[&[1]]), of(&[&[1, 0]]));
    assert_ne!(of(&[b"ab", b"c"]), of(&[b"a", b"bc"]));
    assert_ne!(of(&[b"ab", b"cd"]), of(&[b"cd", b"ab"]));
    let wide = of(&[&[0u8; 4096]]);
    assert_ne!(wide >> 64, wide & u128::from(u64::MAX), "two lanes");
}

/// The pool is laid out from a base the engine aligns to the block size,
/// and where that base falls in the allocation depends on the address the
/// allocator returns. Simulators built at different addresses, with the same
/// bytes in their buffers, must give one digest: the explorer replays every
/// state on a fresh simulator, and the audit fails if a replay digests
/// differently. On macOS large allocations are page-aligned, so only another
/// allocator (glibc's, on Linux) shows this.
#[test]
fn where_the_pool_was_allocated_does_not_count() {
    let mut digests = Vec::new();
    let mut ballast: Vec<Vec<u8>> = Vec::new();
    for k in 0..64usize {
        // Shift the heap so the next pool lands at another address.
        ballast.push(vec![0u8; 16 * (k % 7 + 1)]);
        let mut io = SimIo::with_chooser(LIMITS, 1, Faults::NONE, Chooser::seeded(1));
        io.buf(TX)[..1000].copy_from_slice(&pattern(None));
        io.buf(RX)[..10].copy_from_slice(b"0123456789");
        digests.push(digest_of(&io));
    }
    assert!(
        digests.iter().all(|d| *d == digests[0]),
        "{} distinct digests of one state",
        {
            let mut seen = digests.clone();
            seen.sort_unstable();
            seen.dedup();
            seen.len()
        }
    );
    drop(ballast);
}

/// The pool goes in by its nonzero bytes and where they are: a byte moved
/// within a buffer, or to the next buffer, is another state; a zero written
/// over a zero is the same one.
#[test]
fn where_a_byte_lies_in_the_pool_counts_and_zeros_do_not_hide_it() {
    let at = |buf: BufId, i: usize| {
        let mut io = seeded();
        io.buf(buf)[i] = 1;
        digest_of(&io)
    };
    assert_ne!(at(TX, 10), at(TX, 11));
    assert_ne!(at(TX, 4095), at(RX, 0));
    assert_ne!(at(TX, 0), digest_of(&seeded()));
    let mut zeroed = seeded();
    zeroed.buf(TX)[..100].fill(0);
    assert_eq!(digest_of(&zeroed), digest_of(&seeded()));
}

/// A file "/f" holding `bytes`, synced or not, on a disk with room for
/// `room` bytes a file, more than it holds; the buffers cleared after, so
/// that only the disk differs.
#[cfg(test)]
fn on_disk(bytes: &[u8], synced: bool, room: usize) -> u128 {
    let limits = Limits::BASE
        .with_sockets_max(1)
        .with_files_max(1)
        .with_buffers(2)
        .with_buffer_size(4096)
        .with_ops_max(4);
    let mut io = SimIo::new(limits, 1, Faults::NONE);
    io.setup_disk(
        DiskConfig::BASE
            .with_max_files(4)
            .with_max_dirs(2)
            .with_max_bytes_per_file(room)
            .with_max_name_len(32),
    );
    io.buf(BufId::new(0))[..3].copy_from_slice(b"/f\0");
    io.buf(BufId::new(1))[..bytes.len()].copy_from_slice(bytes);
    let rw = OpenFlags::NONE
        .with_read(true)
        .with_write(true)
        .with_create(true);
    let slot = FileSlot::new(0);
    let mut ops = vec![
        Op::FileOpen {
            slot,
            path_buf: BufId::new(0),
            path_off: 0,
            path_len: 3,
            flags: rw,
        },
        Op::FileWrite {
            slot,
            buf: BufId::new(1),
            off: 0,
            len: bytes.len() as u32,
            file_off: 0,
        },
    ];
    if synced {
        ops.push(Op::FileSync {
            slot,
            datasync: false,
        });
    }
    let mut out = Completions::new(4);
    for (t, op) in ops.into_iter().enumerate() {
        io.submit(Token::new(t as u64 + 1), op).unwrap();
        while out.is_empty() {
            io.tick(true, &mut out).unwrap();
        }
        let r = out.pop().unwrap().result();
        assert!(r >= 0, "operation {t}: {r}");
    }
    io.buf(BufId::new(0)).fill(0);
    io.buf(BufId::new(1)).fill(0);
    digest_of(&io)
}

/// The disk goes in by what its files hold, durable or in the write log,
/// and not by the room it was built with.
#[test]
fn a_files_bytes_count_on_the_disk_and_its_empty_room_does_not() {
    let bytes = pattern(None)[..600].to_vec();
    let mut other = bytes.clone();
    other[599] ^= 1;
    let room = 16 << 10;
    for synced in [true, false] {
        assert_eq!(on_disk(&bytes, synced, room), on_disk(&bytes, synced, room));
        assert_eq!(
            on_disk(&bytes, synced, room),
            on_disk(&bytes, synced, 2 * room),
            "synced {synced}"
        );
        assert_ne!(
            on_disk(&bytes, synced, room),
            on_disk(&other, synced, room),
            "synced {synced}"
        );
    }
    assert_ne!(on_disk(&bytes, true, room), on_disk(&bytes, false, room));
}
