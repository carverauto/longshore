// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The program's node on the kernel's sockets: two shards on loopback in
//! front of an in-tree origin on a thread of its own. Every key reads the
//! same through the shared port and through each core's own port, the
//! cores relaying to each other over their Unix-domain sockets; and a
//! stop ends both shards within its bound. A shard whose backend fails
//! ends alone: the other serves on, and the keys the failed one owned are
//! answered 503 at once.

use longshore_cached::build::Shared;
use longshore_cached::node::{Node, Note};
use longshore_cached::shard::Ended;
use longshore_cached::start;
use longshore_common::io::posix::PosixIo;
use longshore_common::io::{Completions, Io, Limits, Op, Sock, Token};
use longshore_http_client::server::{Server, ServerConfig};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const KEYS: usize = 12;

/// The tests take ports and directories of their own: one at a time.
pub static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Hold the tests' turn.
pub fn turn() -> std::sync::MutexGuard<'static, ()> {
    ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
pub const BODY: usize = 100_000;

/// `len` bytes that `seed` and each byte's place decide.
pub fn body(seed: usize, len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| ((i * 31 + seed * 7) % 251) as u8)
        .collect()
}

/// An origin on loopback, holding `key-<n>` for each key: its address,
/// what stops it, and its thread.
pub fn origin() -> (SocketAddr, Arc<AtomicBool>, JoinHandle<()>) {
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = Arc::clone(&stop);
    let thread = std::thread::spawn(move || {
        let conns = 8;
        let limits = Limits::BASE
            .with_sockets_max(conns + 1)
            .with_buffers(2 * conns)
            .with_buffer_size(256 * 1024)
            .with_ops_max(conns + 2);
        let mut io = PosixIo::new(limits).expect("the origin's backend");
        let cfg = ServerConfig::builder(Sock::new(0), conns, 1, 0, 256 * 1024, 1 << 40)
            .head_max(16 * 1024)
            .objects_max(KEYS as u32)
            .build()
            .expect("the origin's configuration");
        let mut server = Server::new(cfg);
        let addr = server
            .start(&mut io, "127.0.0.1:0".parse().unwrap())
            .expect("the origin listens");
        for n in 0..KEYS {
            let _: Option<&[u8]> = server.store_object(&format!("/key-{n}"), &body(n, BODY));
        }
        tx.send(addr).unwrap();
        let tick = Op::Timeout { nanos: 20_000_000 };
        io.submit(Token::new(1 << 50), tick).unwrap();
        let mut out = Completions::new(64);
        while !stopping.load(Ordering::Acquire) {
            io.tick(true, &mut out).unwrap();
            while let Some(c) = out.pop() {
                if c.token().get() == 1 << 50 {
                    io.submit(Token::new(1 << 50), tick).unwrap();
                } else {
                    let _: bool = server.on_completion(&mut io, c);
                }
            }
        }
    });
    (rx.recv().unwrap(), stop, thread)
}

/// A port nothing listens on, and the one after it.
pub fn two_ports() -> u16 {
    for _ in 0..100 {
        let a = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = a.local_addr().unwrap().port();
        if port < u16::MAX && TcpListener::bind(("127.0.0.1", port + 1)).is_ok() {
            return port;
        }
    }
    panic!("no two ports free");
}

/// A free port.
pub fn port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// What a node of two cores in front of the origin at `at` shares.
pub fn shared(at: SocketAddr, listen: u16, own: u16, dir: &str) -> Shared {
    shared_with(at, (listen, own), dir, "")
}

/// As [`shared`], with the lines `more` too.
pub fn shared_with(at: SocketAddr, (listen, own): (u16, u16), dir: &str, more: &str) -> Shared {
    let file = format!(
        "\
cached.name = node-test
cached.cores = 2
cached.listen = 127.0.0.1:{listen}
cached.bind = 127.0.0.1
cached.port = {own}
cached.unix_dir = {dir}
cached.portable = true
cached.stop_timeout = 5s
cached.origin.0.bucket = bucket
cached.origin.0.host = origin.test
cached.origin.0.region = us-east-1
cached.origin.0.tls = false
cached.origin.0.address = {at}
serve.connections = 16
store.block = 64KiB
store.memory_chunks = 64
store.paths = 64
origins.connections = 4
{more}"
    );
    let vars: Vec<(OsString, OsString)> = vec![
        ("AWS_ACCESS_KEY_ID".into(), "AKIDEXAMPLE".into()),
        (
            "AWS_SECRET_ACCESS_KEY".into(),
            "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
        ),
    ];
    start::shared(file.as_bytes(), &vars).expect("the node's file reads")
}

/// GET `key` from the cache at `addr`: the answer's status line and body.
pub fn get(addr: SocketAddr, key: &str) -> (String, Vec<u8>) {
    let mut s = TcpStream::connect(addr).expect("the cache answers");
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let ask =
        format!("GET /bucket/{key} HTTP/1.1\r\nHost: cache.test\r\nConnection: close\r\n\r\n");
    s.write_all(ask.as_bytes()).unwrap();
    let mut got = Vec::new();
    let _: usize = s.read_to_end(&mut got).unwrap();
    let end = got
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a whole head");
    let head = String::from_utf8_lossy(&got[..end]).into_owned();
    let status = head.lines().next().unwrap_or_default().to_string();
    (status, got[end + 4..].to_vec())
}

#[test]
fn a_node_of_two_shards_serves_every_key_on_every_port_and_stops_in_time() {
    let _turn = turn();
    let (at, stop_origin, origin_thread) = origin();
    let dir = std::env::temp_dir().join(format!("lsc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (listen, own) = (port(), two_ports());
    let node = Node::start::<PosixIo>(shared(at, listen, own, dir.to_str().unwrap()))
        .expect("the node starts");
    let ports = [listen, own, own + 1];
    for (n, port) in (0..KEYS).flat_map(|n| ports.map(|p| (n, p))) {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let (status, read) = get(addr, &format!("key-{n}"));
        assert_eq!(status, "HTTP/1.1 200 OK", "key-{n} at {port}");
        assert!(
            read == body(n, BODY),
            "key-{n} at {port}: {} bytes",
            read.len()
        );
    }
    let started = Instant::now();
    node.stop();
    let mut stopped = 0;
    while stopped < 2 {
        match node.next(Duration::from_secs(10)) {
            Some(Note::Ended(core, Ended::Stopped { in_time, .. })) => {
                assert!(in_time, "core {core} in time");
                stopped += 1;
            }
            other => panic!("not a stop: {other:?}"),
        }
    }
    assert!(started.elapsed() < Duration::from_secs(5));
    node.join();
    stop_origin.store(true, Ordering::Release);
    origin_thread.join().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The keys of `key-<n>` core `core` of the node at `own` owns.
fn owned(own: u16, core: u16) -> Vec<usize> {
    let node = longshore_s3::shards::Node::new(b"node-test", None, &[own, own + 1]).unwrap();
    let map = longshore_s3::shards::Shards::new().with(node).unwrap();
    (0..KEYS)
        .filter(|n| {
            map.owner(b"bucket", format!("key-{n}").as_bytes())
                .unwrap()
                .core
                == core
        })
        .collect()
}

#[test]
fn a_shard_whose_backend_fails_ends_alone_and_the_other_serves_on() {
    let _turn = turn();
    use crate::flaky::{Flaky, BUILT, FAIL};
    BUILT.store(0, Ordering::Release);
    FAIL.store(false, Ordering::Release);
    let (at, stop_origin, origin_thread) = origin();
    let dir = std::env::temp_dir().join(format!("lsf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (listen, own) = (port(), two_ports());
    let node = Node::start::<Flaky>(shared(at, listen, own, dir.to_str().unwrap()))
        .expect("the node starts");
    let core0 = SocketAddr::from(([127, 0, 0, 1], own));
    let (ours, theirs) = (owned(own, 0), owned(own, 1));
    assert!(
        !ours.is_empty() && !theirs.is_empty(),
        "each core owns some"
    );
    for n in 0..KEYS {
        assert_eq!(get(core0, &format!("key-{n}")).0, "HTTP/1.1 200 OK");
    }
    FAIL.store(true, Ordering::Release);
    match node.next(Duration::from_secs(5)) {
        Some(Note::Ended(1, Ended::Failed(_))) => {}
        other => panic!("core 1 did not fail: {other:?}"),
    }
    for n in &ours {
        let (status, read) = get(core0, &format!("key-{n}"));
        assert_eq!(status, "HTTP/1.1 200 OK", "key-{n}, core 0's");
        assert!(read == body(*n, BODY));
    }
    for n in &theirs {
        let asked = Instant::now();
        let (status, _) = get(core0, &format!("key-{n}"));
        assert_eq!(
            status, "HTTP/1.1 503 Service Unavailable",
            "key-{n}, core 1's"
        );
        assert!(asked.elapsed() < Duration::from_secs(1), "at once");
    }
    node.stop();
    match node.next(Duration::from_secs(10)) {
        Some(Note::Ended(0, Ended::Stopped { in_time: true, .. })) => {}
        other => panic!("core 0 did not stop: {other:?}"),
    }
    node.join();
    stop_origin.store(true, Ordering::Release);
    origin_thread.join().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The node of two shards on `io_uring`, on Linux: every key read through
/// each port, and no relay between its cores failing.
#[cfg(target_os = "linux")]
#[test]
fn on_io_uring_relays_between_cores_do_not_fail() {
    use longshore_common::io::uring::UringIo;
    let _turn = turn();
    let (at, stop_origin, origin_thread) = origin();
    let dir = std::env::temp_dir().join(format!("lsu-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (listen, own) = (port(), two_ports());
    let node = Node::start::<UringIo>(shared(at, listen, own, dir.to_str().unwrap()))
        .expect("the node starts");
    let ports = [listen, own, own + 1];
    for _ in 0..5 {
        for (n, port) in (0..KEYS).flat_map(|n| ports.map(|p| (n, p))) {
            let addr = SocketAddr::from(([127, 0, 0, 1], port));
            let (status, read) = get(addr, &format!("key-{n}"));
            assert_eq!(status, "HTTP/1.1 200 OK", "key-{n} at {port}");
            let want = body(n, BODY);
            if read != want {
                let first = read.iter().zip(&want).position(|(a, b)| a != b);
                let same = read.iter().zip(&want).filter(|(a, b)| a == b).count();
                panic!(
                    "key-{n} at {port}: {} bytes, first wrong at {first:?}, {same} right",
                    read.len()
                );
            }
        }
    }
    node.stop();
    let (mut hops, mut failed) = (0, 0);
    for _ in 0..2 {
        match node.next(Duration::from_secs(10)) {
            Some(Note::Ended(_, Ended::Stopped { counts, .. })) => {
                hops += counts.hopped();
                failed += counts.hops_failed();
            }
            other => panic!("not a stop: {other:?}"),
        }
    }
    node.join();
    stop_origin.store(true, Ordering::Release);
    origin_thread.join().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(hops > 0);
    assert_eq!(failed, 0, "{failed} of {hops} relays failed");
}
