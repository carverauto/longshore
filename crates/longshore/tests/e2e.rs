// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! End-to-end tests of the public API, under an allocator that aborts if the
//! data path allocates.

#[global_allocator]
static ALLOC: longshore::io::alloc_guard::Guard = longshore::io::alloc_guard::Guard;

#[cfg(test)]
#[path = "e2e/mod.rs"]
mod e2e;

#[cfg(test)]
#[cfg(feature = "sim")]
mod object_lock_facade {
    use core::future::Future;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};
    use longshore::client::{Budget, Client, Layout, Output, Pending, Worker};
    use longshore::http::client::ClientConfig;
    use longshore::http::server::{Server, ServerConfig};
    use longshore::io::{BufId, Completions, Io, Limits, Sock};
    use longshore::sim::{Faults, SimIo};
    use longshore::store::creds::Credentials;
    use longshore::store::object_lock::{
        LegalHold, ObjectLock, ObjectLockConfiguration, ObjectLockMode, Retention,
    };
    use longshore::store::report::{End, Expect, Put, Report, VersionId};
    use longshore::store::s3::{Config, Endpoint, Vendor, S3};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::time::{Duration, Instant};

    struct Rig {
        io: SimIo,
        worker: Worker,
        server: Server,
        out: Completions,
        client: Client,
    }

    impl Rig {
        fn new() -> Self {
            const CONNS: u32 = 2;
            const BUF: u32 = 16 * 1024;
            let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 85)), 80);
            let limits = Limits::BASE
                .with_sockets_max(1 + CONNS * 2)
                .with_buffers(8)
                .with_buffer_size(BUF)
                .with_small_buffers(CONNS)
                .with_small_buffer_size(4096)
                .with_ops_max(CONNS * 3 + 4);
            let mut io = SimIo::new(limits, 42, Faults::default());
            let mut server = Server::new(
                ServerConfig::builder(Sock::new(0), CONNS, 1 + CONNS, 0, BUF, 2 << 40)
                    .head_max(4096)
                    .objects_max(4)
                    .checksum(|b: &[u8]| {
                        longshore::checksum::crc64_header_value(longshore::checksum::crc64_nvme(b))
                    })
                    .build()
                    .unwrap(),
            );
            server.enable_object_lock(None);
            let _: SocketAddr = server.start(&mut io, addr).unwrap();
            let http = ClientConfig::builder(CONNS, 1, limits.buffers(), BUF, 1 << 40)
                .head_max(4096)
                .build()
                .unwrap();
            let cfg = Config::new(
                Vendor::S3,
                "bucket.objects.test".into(),
                "us-test-1".into(),
                Credentials::new("AKIDEXAMPLE", "secret").unwrap(),
                http,
                Endpoint::Fixed(addr),
            );
            let layout = Layout::new(4, BufId::new(6), 2, 7 << 40, 10_000_000);
            let (mut worker, lane) = Worker::new(&mut io, S3::new(cfg), layout).unwrap();
            worker.start(&mut io);
            Self {
                io,
                worker,
                server,
                out: Completions::new(16),
                client: unsafe { Client::over(vec![lane]) },
            }
        }

        fn pump(&mut self) {
            self.worker.turn(&mut self.io);
            self.io.tick(true, &mut self.out).expect("deadlock");
            while let Some(c) = self.out.pop() {
                if !self.worker.on_completion(&mut self.io, c) {
                    assert!(self.server.on_completion(&mut self.io, c));
                }
            }
            self.worker.turn(&mut self.io);
        }

        fn run<T: Output>(&mut self, pending: Pending<T>) -> T {
            let mut pending = pin!(pending);
            let mut cx = Context::from_waker(Waker::noop());
            for _ in 0..100_000 {
                if let Poll::Ready(v) = pending.as_mut().poll(&mut cx) {
                    return v;
                }
                self.pump();
            }
            panic!("stalled");
        }

        fn buffer(&mut self) -> longshore::client::Buffer {
            let c = self.client.clone();
            let mut taking = pin!(c.buffer());
            let mut cx = Context::from_waker(Waker::noop());
            for _ in 0..100_000 {
                if let Poll::Ready(b) = taking.as_mut().poll(&mut cx) {
                    return b;
                }
                self.pump();
            }
            panic!("no buffer");
        }
    }

    fn status(r: &Result<Report, longshore::client::Error>) -> (u16, Option<VersionId>) {
        let End::Answered(a) = r.as_ref().unwrap().end() else {
            panic!("not answered");
        };
        (a.status(), a.version())
    }

    #[test]
    fn object_lock_facade_end_to_end() {
        let mut r = Rig::new();
        let budget = Budget::once(Instant::now() + Duration::from_secs(60));
        let client = r.client.clone();
        let buf = r.buffer();

        let (cfg_res, mut buf) = r.run(client.get_object_lock_configuration(buf, budget));
        let End::Answered(ca) = cfg_res.unwrap().end() else {
            panic!("expected cfg answer");
        };
        assert_eq!(ca.status(), 200);
        assert!(
            ObjectLockConfiguration::parse(&buf.as_slice()[..ca.body_len() as usize])
                .unwrap()
                .is_enabled()
        );

        let until = r.io.unix_secs() + 60;
        let lock = ObjectLock::new()
            .with_retention(Some(Retention::new(ObjectLockMode::Compliance, until)))
            .with_legal_hold(Some(LegalHold::On));
        buf.as_mut_slice()[..4].copy_from_slice(b"worm");
        let (put_res, buf) =
            r.run(client.put("k", buf, 4, &Put::default().with_object_lock(lock), budget));
        let (st, ver) = status(&put_res);
        assert_eq!(st, 200);

        let h = r.run(client.head("k", &Expect::default().with_version(ver), budget));
        let End::Answered(ha) = h.unwrap().end() else {
            panic!("expected head answer");
        };
        assert_eq!(
            (
                ha.object_lock_mode(),
                ha.object_lock_retain_until(),
                ha.object_lock_legal_hold()
            ),
            (
                Some(ObjectLockMode::Compliance),
                Some(until),
                Some(LegalHold::On)
            )
        );

        assert_eq!(
            status(&r.run(client.erase_version("k", ver.as_ref(), true, budget))).0,
            403
        );
        let (lh_res, _buf) =
            r.run(client.put_object_legal_hold("k", ver.as_ref(), LegalHold::Off, buf, budget));
        assert_eq!(status(&lh_res).0, 200);
        r.io.advance_secs(61);
        assert_eq!(
            status(&r.run(client.erase_version("k", ver.as_ref(), false, budget))).0,
            204
        );
    }
}
