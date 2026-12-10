// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Cache `Route` bypass, invalidation, and owner notice tests for S3 Object
//! Lock operations on [`Client`].

use super::common::*;
use super::rig::*;
use super::{answered, once};
use longshore_s3::client::{Buffer, Client, Layout, Output, Pending, Route, Worker, NOTICES};
use longshore_s3::membership::Membership;
use longshore_s3::object_lock::{
    LegalHold, ObjectLock, ObjectLockConfiguration, ObjectLockMode, Retention,
};
use longshore_s3::report::{Answer, Expect, Put};
use longshore_s3::shards::{Node, Shards};
use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

struct RoutedLockRig {
    io: SimIo,
    worker: Worker,
    origin: Server,
    shard: Server,
    out: Completions,
    client: Client,
}

fn routed_server(listener: u32, first_sock: u32, first_buf: u32, tokens: u64) -> Server {
    Server::new(
        server::ServerConfig::builder(
            Sock::new(listener),
            CONNS,
            first_sock,
            first_buf,
            BUF,
            tokens,
        )
        .head_max(2048)
        .objects_max(8)
        .checksum(|b: &[u8]| longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(b)))
        .build()
        .unwrap(),
    )
}

fn routed_store(
    addr: SocketAddr,
    sock: u32,
    head: u32,
    tokens: u64,
    bucket: Option<&str>,
) -> Config {
    Config::new(
        longshore_s3::s3::Vendor::S3,
        "bucket.objects.test".into(),
        "us-test-1".into(),
        Credentials::new("AKIDEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY").unwrap(),
        http_config(sock, head, tokens),
        Endpoint::Fixed(addr),
    )
    .with_bucket_in_path(bucket.map(str::to_string))
    .with_port(addr.port())
    .with_requests_max(4 + NOTICES)
    .with_attempts_max(if bucket.is_some() { 1 } else { 3 })
}

impl RoutedLockRig {
    fn new() -> Self {
        const SHARD: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 90)), 9100);
        let routed = Limits::BASE
            .with_sockets_max(1 + 2 * CONNS + 1 + 2 * CONNS)
            .with_buffers(8 + 2 * CONNS)
            .with_buffer_size(BUF)
            .with_small_buffers(2 * CONNS)
            .with_small_buffer_size(HEAD_MAX)
            .with_ops_max(64);
        let mut io = SimIo::new(routed, 9, Faults::default());

        let mut origin = routed_server(0, 1 + CONNS, 0, 2 << 40);
        origin.enable_object_lock(None);
        let _: SocketAddr = origin.start(&mut io, ADDR).unwrap();

        let shard_sock = 1 + 2 * CONNS;
        let mut shard = routed_server(shard_sock, shard_sock + 1, 8, 4 << 40);
        shard.serve_bucket_in_path("bucket");
        let _: SocketAddr = shard.start(&mut io, SHARD).unwrap();

        let smalls = routed.buffers();
        let origin_cfg = routed_store(ADDR, 1, smalls, 1 << 40, None);
        let cache_cfg = routed_store(
            SHARD,
            shard_sock + 1 + CONNS,
            smalls + CONNS,
            3 << 40,
            Some("bucket"),
        );
        let membership = Arc::new(Membership::new());
        let node = Node::new(b"cache-0", Some(SHARD.ip()), &[SHARD.port()]).unwrap();
        assert!(membership.publish(&Shards::new().with(node).unwrap()));
        let route = Route::new(S3::new(cache_cfg), membership, "bucket", 50 * MS);
        let layout = Layout::new(4, TX, 2, TOKEN_BASE, 10 * MS);
        let (worker, lane) = Worker::new(&mut io, S3::new(origin_cfg), layout).unwrap();
        let mut worker = worker.with_route(route);
        worker.start(&mut io);
        Self {
            io,
            worker,
            origin,
            shard,
            out: Completions::new(32),
            client: unsafe { Client::over(vec![lane]) },
        }
    }

    fn pump(&mut self) {
        self.worker.turn(&mut self.io);
        self.io.tick(true, &mut self.out).expect("deadlock");
        while let Some(c) = self.out.pop() {
            if !self.worker.on_completion(&mut self.io, c)
                && !self.origin.on_completion(&mut self.io, c)
            {
                assert!(self.shard.on_completion(&mut self.io, c));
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
        panic!("operation stalled");
    }

    fn buffer(&mut self) -> Buffer {
        let c = self.client.clone();
        let mut taking = pin!(c.buffer());
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..100_000 {
            if let Poll::Ready(b) = taking.as_mut().poll(&mut cx) {
                return b;
            }
            self.pump();
        }
        panic!("no buffer came back");
    }

    fn wait(&mut self, ns: u64) {
        let until = self.io.now_ns() + ns;
        while self.io.now_ns() < until {
            self.pump();
        }
    }

    fn acknowledge_notice(&mut self) {
        assert_eq!(self.worker.route().unwrap().untold(), 1);
        self.shard
            .script(Behavior::Raw(b"HTTP/1.1 204 No Content\r\n\r\n"));
        self.wait(100 * MS);
        assert_eq!(self.worker.route().unwrap().untold(), 0);
    }

    fn head_bypassing_shard(&mut self, key: &str) -> Answer {
        let shard_before = self.shard.requests();
        let head = answered(&self.run(self.client.head(key, &Expect::default(), once())));
        assert_eq!(self.shard.requests(), shard_before);
        head
    }
}

#[test]
fn object_lock_operations_bypass_cache_shard_to_origin() {
    let mut r = RoutedLockRig::new();
    let until = r.io.unix_secs() + 600;
    let mut buf = r.buffer();
    fill(&mut buf, 4);

    // Put with ObjectLock bypasses cache shard.
    let ret = Retention::new(ObjectLockMode::Governance, until).unwrap();
    let lock = ObjectLock::new().with_retention(Some(ret));
    let (r_put, buf) = r.run(r.client.put(
        "worm",
        buf,
        LEN,
        &Put::default().with_object_lock(lock),
        once(),
    ));
    let ver = answered(&r_put).version();
    assert_eq!(r.shard.requests(), 0);
    assert_eq!(r.origin.requests(), 1);

    let cfg = ObjectLockConfiguration::enabled(None);
    let (r_put_cfg, buf) = r.run(r.client.put_object_lock_configuration(&cfg, buf, once()));
    assert_eq!(answered(&r_put_cfg).status(), 200);
    let (r_get_cfg, buf) = r.run(r.client.get_object_lock_configuration(buf, once()));
    assert_eq!(answered(&r_get_cfg).status(), 200);
    let (r_get_ret, buf) = r.run(
        r.client
            .get_object_retention("worm", ver.as_ref(), buf, once()),
    );
    assert_eq!(answered(&r_get_ret).status(), 200);
    let (r_put_ret, buf) =
        r.run(
            r.client
                .put_object_retention("worm", ver.as_ref(), Some(&ret), false, buf, once()),
        );
    assert_eq!(answered(&r_put_ret).status(), 200);
    let (r_put_lh, buf) =
        r.run(
            r.client
                .put_object_legal_hold("worm", ver.as_ref(), LegalHold::Off, buf, once()),
        );
    assert_eq!(answered(&r_put_lh).status(), 200);
    let (r_get_lh, mut buf) =
        r.run(
            r.client
                .get_object_legal_hold("worm", ver.as_ref(), buf, once()),
        );
    assert_eq!(answered(&r_get_lh).status(), 200);
    assert_eq!(
        answered(&r.run(r.client.erase_version("worm", ver.as_ref(), true, once()))).status(),
        204
    );
    assert_eq!(
        r.shard.requests(),
        0,
        "all Object Lock ops must bypass shard"
    );

    // Plain Put without ObjectLock still routes through shard.
    fill(&mut buf, 5);
    let (plain, _buf) = r.run(r.client.put("plain", buf, LEN, &Put::default(), once()));
    assert_eq!(answered(&plain).status(), 200);
    assert_eq!(r.shard.requests(), 1);
}

#[test]
fn origin_direct_object_lock_writes_invalidate_cache_and_notify_owner() {
    let mut r = RoutedLockRig::new();
    let until = r.io.unix_secs() + 600;
    let _: Option<&[u8]> = r.shard.store_object("/k", &[b'c'; LEN]);

    let initial = answered(&r.run(r.client.head("k", &Expect::default(), once())));
    assert_eq!((initial.status(), initial.object_lock_mode()), (200, None));
    assert_eq!((r.shard.requests(), r.origin.requests()), (1, 0));

    let mut buf = r.buffer();
    fill(&mut buf, 7);
    let ret = Retention::new(ObjectLockMode::Governance, until).unwrap();
    let lock = ObjectLock::new()
        .with_retention(Some(ret))
        .with_legal_hold(Some(LegalHold::On));
    let (put_res, buf) = r.run(r.client.put(
        "k",
        buf,
        LEN,
        &Put::default().with_object_lock(lock),
        once(),
    ));
    let ver = answered(&put_res).version();
    let after_put = r.head_bypassing_shard("k");
    assert_eq!(
        after_put.object_lock_mode(),
        Some(ObjectLockMode::Governance)
    );
    assert_eq!(after_put.object_lock_retain_until(), Some(until));
    assert_eq!(after_put.object_lock_legal_hold(), Some(LegalHold::On));
    r.acknowledge_notice();

    let (lh_res, buf) =
        r.run(
            r.client
                .put_object_legal_hold("k", ver.as_ref(), LegalHold::Off, buf, once()),
        );
    assert_eq!(answered(&lh_res).status(), 200);
    assert_eq!(
        r.head_bypassing_shard("k").object_lock_legal_hold(),
        Some(LegalHold::Off)
    );
    r.acknowledge_notice();

    let (ret_res, buf) =
        r.run(
            r.client
                .put_object_retention("k", ver.as_ref(), None, true, buf, once()),
        );
    assert_eq!(answered(&ret_res).status(), 200);
    assert_eq!(r.head_bypassing_shard("k").object_lock_mode(), None);
    r.acknowledge_notice();

    let erase_res = answered(&r.run(r.client.erase_version("k", None, false, once())));
    assert_eq!(erase_res.status(), 204);
    assert_eq!(r.head_bypassing_shard("k").status(), 404);
    r.acknowledge_notice();

    let cfg = ObjectLockConfiguration::enabled(None);
    let (put_cfg, buf) = r.run(r.client.put_object_lock_configuration(&cfg, buf, once()));
    assert_eq!(answered(&put_cfg).status(), 200);
    let (get_cfg, buf) = r.run(r.client.get_object_lock_configuration(buf, once()));
    assert_eq!(answered(&get_cfg).status(), 200);
    assert_eq!(r.worker.route().unwrap().untold(), 0);
    verify_compliance_lock_notice(&mut r, until, buf);
}

fn verify_compliance_lock_notice(r: &mut RoutedLockRig, until: u64, mut buf: Buffer) {
    fill(&mut buf, 8);
    let comp = ObjectLock::new().with_retention(Retention::new(ObjectLockMode::Compliance, until));
    let (comp_put, _buf) = r.run(r.client.put(
        "locked",
        buf,
        LEN,
        &Put::default().with_object_lock(comp),
        once(),
    ));
    let comp_ver = answered(&comp_put).version();
    r.acknowledge_notice();

    let refused = answered(&r.run(r.client.erase_version(
        "locked",
        comp_ver.as_ref(),
        true,
        once(),
    )));
    assert_eq!(refused.status(), 403);
    assert_eq!(r.worker.route().unwrap().untold(), 0);
}
