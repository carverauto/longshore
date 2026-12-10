// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Zero-allocation verification for the threaded S3 client over `longshore_mailbox`.

#![cfg(not(longshore_model))]

use longshore_common::io::alloc_guard::Guard;

#[global_allocator]
static ALLOC: Guard = Guard;

#[cfg(test)]
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod loopback;

#[cfg(test)]
#[path = "alloc/exact_multipart.rs"]
mod exact_multipart;

#[test]
fn builder_rejects_zero_waiters_with_setting_error() {
    use longshore_s3::client::{BuildError, Builder};
    use longshore_s3::creds::Credentials;

    let b = Builder::new(
        "bucket.s3.example.com",
        "us-east-1",
        Credentials::new("AKIDEXAMPLE", "secret").unwrap(),
    )
    .nameservers(vec!["192.0.2.53:53".parse().unwrap()])
    .waiters(0);
    assert!(matches!(b.build(), Err(BuildError::Setting(_))));
}

#[cfg(test)]
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod threaded {
    use super::loopback::ServerThread;
    use core::future::Future;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};
    use longshore_common::io::alloc_guard::sealed;
    use longshore_common::io::{Limits, Sock};
    use longshore_http_client::server;
    use longshore_mailbox::block_on;
    use longshore_s3::client::Client;
    use std::sync::{Arc, Barrier};

    const SIZE: u32 = 16 * 1024;
    const CONNS: u32 = 2;
    const CALLERS: usize = 4;
    const ROUNDS: usize = 6;

    #[test]
    fn threaded_client_operations_allocate_nothing_after_waker_warmup() {
        let server = ServerThread::start(
            Limits::BASE
                .with_sockets_max(1 + CONNS * 2)
                .with_buffers(2 * CONNS * 2)
                .with_buffer_size(SIZE)
                .with_ops_max(CONNS * 6 + 3),
            server::ServerConfig::builder(Sock::new(0), CONNS * 2, 1, 0, SIZE, 2 << 40)
                .head_max(4096)
                .objects_max((CALLERS * 2) as u32)
                .build()
                .unwrap(),
        );

        let b = server
            .builder(CONNS, SIZE)
            .threads(2)
            // Fewer buffers and slots than callers to force slot/buffer waiter contention.
            .buffers(1)
            .operations(1)
            // One slot leaves none for an upload stream beside its abort's.
            .streams(0)
            .waiters(32);

        let client = b.build().expect("client build on portable backend");
        let start_barrier = Arc::new(Barrier::new(CALLERS));
        let end_barrier = Arc::new(Barrier::new(CALLERS));

        let callers: Vec<_> = (0..CALLERS)
            .map(|caller| {
                let client = client.clone();
                let start = start_barrier.clone();
                let end = end_barrier.clone();
                let key = format!("alloc-key-{caller}");
                let detach_key = format!("alloc-detach-{caller}");
                std::thread::spawn(move || {
                    // Warm this thread's block_on waker before sealing allocations.
                    block_on(core::future::ready(()));
                    let _: std::sync::BarrierWaitResult = start.wait();
                    sealed(|| caller_rounds(&client, &key, &detach_key, caller));
                    let _: std::sync::BarrierWaitResult = end.wait();
                })
            })
            .collect();

        for c in callers {
            c.join().expect("caller thread failed");
        }

        drop(client);
        server.stop();
    }

    #[test]
    fn threaded_client_object_lock_allocates_nothing_under_sealed() {
        use longshore_s3::client::{Budget, Builder};
        use longshore_s3::creds::Credentials;
        use longshore_s3::object_lock::{
            LegalHold, ObjectLock, ObjectLockConfiguration, ObjectLockMode, Retention,
        };
        use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

        let (addr, stop, wake, srv_thread) = start_locked_server();
        let client = Builder::new(
            "bucket.objects.test",
            "us-test-1",
            Credentials::new("AKIDEXAMPLE", "secret").unwrap(),
        )
        .port(addr.port())
        .address(Some(addr))
        .connections(2)
        .buffer_size(SIZE)
        .portable(true)
        .threads(1)
        .buffers(2)
        .operations(4)
        .waiters(8)
        .build()
        .expect("client build");

        block_on(core::future::ready(()));
        let budget = Budget::once(Instant::now() + Duration::from_secs(60));
        let future_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3600;
        let ret = Retention::new(ObjectLockMode::Governance, future_secs).unwrap();
        let cfg = ObjectLockConfiguration::enabled(None);
        let lock = ObjectLock::new()
            .with_retention(Some(ret))
            .with_legal_hold(Some(LegalHold::On));

        sealed(|| {
            run_object_lock_sealed(&client, budget, &cfg, &ret, lock);
        });

        drop(client);
        stop.store(true, std::sync::atomic::Ordering::Release);
        wake.wake();
        srv_thread.join().expect("locked server thread");
    }

    fn start_locked_server() -> (
        std::net::SocketAddr,
        Arc<std::sync::atomic::AtomicBool>,
        Arc<dyn longshore_common::io::Wake>,
        std::thread::JoinHandle<()>,
    ) {
        use longshore_common::io::posix::PosixIo;
        use longshore_common::io::{Completions, Io, Op, Token};
        use std::net::{IpAddr, Ipv4Addr, SocketAddr};
        use std::sync::atomic::{AtomicBool, Ordering};

        const WAKE_TOK: Token = Token::new(9 << 40);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let limits = Limits::BASE
                .with_sockets_max(1 + CONNS * 2)
                .with_buffers(2 * CONNS * 2)
                .with_buffer_size(SIZE)
                .with_ops_max(CONNS * 6 + 3);
            let cfg = server::ServerConfig::builder(Sock::new(0), CONNS * 2, 1, 0, SIZE, 2 << 40)
                .head_max(4096)
                .objects_max(8)
                .checksum(|b: &[u8]| {
                    longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(b))
                })
                .build()
                .unwrap();
            let mut io = PosixIo::new(limits).expect("server PosixIo");
            let wake = io.waker().expect("server waker");
            let mut srv = server::Server::new(cfg);
            srv.enable_object_lock(None);
            let addr = srv
                .start(&mut io, SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
                .expect("server start");
            io.submit(WAKE_TOK, Op::AwaitWake).expect("arm wake");
            tx.send((addr, wake)).unwrap();
            let mut out = Completions::new(32);
            while !stop_srv.load(Ordering::Acquire) {
                io.tick(true, &mut out).expect("server tick");
                while let Some(c) = out.pop() {
                    if c.token() == WAKE_TOK && !stop_srv.load(Ordering::Acquire) {
                        io.submit(WAKE_TOK, Op::AwaitWake).expect("rearm wake");
                    } else {
                        let _: bool = srv.on_completion(&mut io, c);
                    }
                }
            }
        });
        let (addr, wake) = rx.recv().expect("server ready");
        (addr, stop, wake, handle)
    }

    fn run_object_lock_sealed(
        client: &Client,
        budget: longshore_s3::client::Budget,
        cfg: &longshore_s3::object_lock::ObjectLockConfiguration,
        ret: &longshore_s3::object_lock::Retention,
        lock: longshore_s3::object_lock::ObjectLock,
    ) {
        use longshore_s3::object_lock::{LegalHold, ObjectLockConfiguration, Retention};
        use longshore_s3::report::{End, Expect, Put};

        let buf = client.buffer_blocking();
        let (r_put_cfg, buf) = block_on(client.put_object_lock_configuration(cfg, buf, budget));
        assert!(matches!(r_put_cfg.unwrap().end(), End::Answered(ca) if ca.status() == 200));
        let (r_get_cfg, mut buf) = client.get_object_lock_configuration(buf, budget).wait();
        let End::Answered(ga) = r_get_cfg.unwrap().end() else {
            panic!("cfg")
        };
        assert_eq!(
            ObjectLockConfiguration::parse(&buf.as_slice()[..ga.body_len() as usize]),
            Ok(*cfg)
        );

        buf.as_mut_slice()[..8].copy_from_slice(b"worm-obj");
        let put = Put::default().with_object_lock(lock);
        let (r_put, buf) = client.put("worm-k", buf, 8, &put, budget).wait();
        let End::Answered(pa) = r_put.unwrap().end() else {
            panic!("put")
        };
        let ver = pa.version();
        assert_eq!(pa.object_lock_mode(), None);

        let expect = Expect::default().with_version(ver);
        let h = block_on(client.head("worm-k", &expect, budget)).unwrap();
        assert!(matches!(h.end(), End::Answered(ha) if ha.object_lock_mode() == Some(ret.mode())));
        let (g, buf) = client.get("worm-k", None, &expect, buf, budget).wait();
        assert!(matches!(g.unwrap().end(), End::Answered(g_ans) if g_ans.body_len() == 8));

        let (r_get_ret, buf) =
            block_on(client.get_object_retention("worm-k", ver.as_ref(), buf, budget));
        let End::Answered(ra) = r_get_ret.unwrap().end() else {
            panic!("get ret")
        };
        assert_eq!(
            Retention::parse(&buf.as_slice()[..ra.body_len() as usize]),
            Ok(Some(*ret))
        );

        let (r_put_lh, buf) = client
            .put_object_legal_hold("worm-k", ver.as_ref(), LegalHold::Off, buf, budget)
            .wait();
        assert!(matches!(r_put_lh.unwrap().end(), End::Answered(lpa) if lpa.status() == 200));
        let (r_get_lh, buf) =
            block_on(client.get_object_legal_hold("worm-k", ver.as_ref(), buf, budget));
        let End::Answered(la) = r_get_lh.unwrap().end() else {
            panic!("get lh")
        };
        assert_eq!(
            LegalHold::parse_xml(&buf.as_slice()[..la.body_len() as usize]),
            Ok(LegalHold::Off)
        );

        let (r_clear_ret, buf) = client
            .put_object_retention("worm-k", ver.as_ref(), None, true, buf, budget)
            .wait();
        assert!(matches!(r_clear_ret.unwrap().end(), End::Answered(cra) if cra.status() == 200));
        drop(buf);

        let d = block_on(client.erase_version("worm-k", ver.as_ref(), false, budget)).unwrap();
        assert!(matches!(d.end(), End::Answered(da) if da.status() == 204));
    }

    /// One caller's `ROUNDS` rounds on its own keys, then erasing them.
    fn caller_rounds(client: &Client, key: &str, detach_key: &str, caller: usize) {
        let payload = [0x5au8; 512];
        for round in 0..ROUNDS {
            round_trip_then_drop_pending(client, key, detach_key, &payload, caller + round, round);
        }

        assert_eq!(client.erase(key).wait(), Ok(()));
        assert_eq!(block_on(client.erase(detach_key)), Ok(()));
    }

    /// Stores and fetches `payload` under `key`, alternating blocking and
    /// `block_on` forms by `buffer_turn` and `round`, then drops a pending
    /// store and a pending erase of `detach_key`.
    fn round_trip_then_drop_pending(
        client: &Client,
        key: &str,
        detach_key: &str,
        payload: &[u8],
        buffer_turn: usize,
        round: usize,
    ) {
        let mut body = if buffer_turn.is_multiple_of(2) {
            client.buffer_blocking()
        } else {
            block_on(client.buffer())
        };
        body.as_mut_slice()[..payload.len()].copy_from_slice(payload);

        let (stored, body) = if round.is_multiple_of(2) {
            client.store(key, body, payload.len()).wait()
        } else {
            block_on(client.store(key, body, payload.len()))
        };
        assert_eq!(stored, Ok(()));

        let (fetched, body) = if round.is_multiple_of(2) {
            block_on(client.fetch(key, body))
        } else {
            client.fetch(key, body).wait()
        };
        assert_eq!(fetched, Ok(Some(payload.len())));
        assert_eq!(&body.as_slice()[..payload.len()], payload);

        // Exercise dropped Pending detach with a lent buffer.
        {
            let mut cx = Context::from_waker(Waker::noop());
            let mut pending = pin!(client.store(detach_key, body, 64));
            match pending.as_mut().poll(&mut cx) {
                // Dropped in flight next: the detach is what this exercises.
                Poll::Pending => {}
                // Finished already: nothing is left to detach, which is also fine.
                Poll::Ready(_) => {}
            }
        }

        // Exercise dropped Pending detach without a lent buffer.
        {
            let mut cx = Context::from_waker(Waker::noop());
            let mut pending = pin!(client.erase(detach_key));
            match pending.as_mut().poll(&mut cx) {
                // Dropped in flight next: the detach is what this exercises.
                Poll::Pending => {}
                // Finished already: nothing is left to detach, which is also fine.
                Poll::Ready(_) => {}
            }
        }
    }
}
