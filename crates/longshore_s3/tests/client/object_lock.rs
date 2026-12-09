// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Stage-2 black-box acceptance tests for S3 Object Lock on [`Client`]:
//! configuration, retention, legal hold, versioned delete, `Error::TooLong`,
//! and cache `Route` bypass over simulated workers.

#[cfg(test)]
#[path = "../store/common/mod.rs"]
mod common;
#[cfg(test)]
mod rig;

use common::*;
use longshore_s3::client::{
    Budget, Buffer, Client, Error, Layout, Output, Pending, Route, Worker, NOTICES,
};
use longshore_s3::membership::Membership;
use longshore_s3::object_lock::{
    DefaultRetention, DefaultRetentionPeriod, LegalHold, ObjectLock, ObjectLockConfiguration,
    ObjectLockMode, Retention,
};
use longshore_s3::report::{Answer, End, Expect, Put, Report};
use longshore_s3::shards::{Node, Shards};
use rig::*;
use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

#[cfg(test)]
fn once() -> Budget {
    Budget::once(Instant::now() + Duration::from_secs(3600))
}

#[cfg(test)]
fn answered(res: &Result<Report, Error>) -> Answer {
    let rep = res.as_ref().expect("operation sent");
    let End::Answered(ans) = rep.end() else {
        panic!("expected End::Answered, got {rep:?}");
    };
    ans
}

#[test]
fn client_bucket_config_and_put_head_get_object_lock() {
    let mut r = rig(1);
    r.lanes[0].server.keep_versions();

    let buf = r.buffer();
    let (r_missing, buf) = r.run(r.client.get_object_lock_configuration(buf, once()));
    assert_eq!(answered(&r_missing).status(), 404);

    let default_ret =
        DefaultRetention::new(ObjectLockMode::Governance, DefaultRetentionPeriod::Days(1)).unwrap();
    let cfg = ObjectLockConfiguration::enabled(Some(default_ret));
    let (r_put_cfg, buf) = r.run(r.client.put_object_lock_configuration(&cfg, buf, once()));
    assert_eq!(answered(&r_put_cfg).status(), 200);

    let (r_get_cfg, mut buf) = r.run(r.client.get_object_lock_configuration(buf, once()));
    let ans = answered(&r_get_cfg);
    assert_eq!(ans.status(), 200);
    let parsed =
        ObjectLockConfiguration::parse(&buf.as_slice()[..ans.body_len() as usize]).unwrap();
    assert_eq!(parsed, cfg);

    // Plain Put inherits default retention; Put response never fabricates lock headers.
    fill(&mut buf, 1);
    let (put_res, buf) = r.run(r.client.put("inherited", buf, LEN, &Put::default(), once()));
    let put_ans = answered(&put_res);
    assert_eq!(put_ans.status(), 200);
    assert_eq!(
        (
            put_ans.object_lock_mode(),
            put_ans.object_lock_retain_until(),
            put_ans.object_lock_legal_hold(),
        ),
        (None, None, None)
    );

    let expected_until = r.lanes[0].io.unix_secs() + 86_400;
    let expect = Expect::default().with_version(put_ans.version());
    let head = answered(&r.run(r.client.head("inherited", &expect, once())));
    assert_eq!(head.object_lock_mode(), Some(ObjectLockMode::Governance));
    assert_eq!(head.object_lock_retain_until(), Some(expected_until));
    assert_eq!(head.object_lock_legal_hold(), None);

    let (get_res, _buf) = r.run(r.client.get("inherited", None, &expect, buf, once()));
    let get_ans = answered(&get_res);
    assert_eq!(get_ans.object_lock_mode(), Some(ObjectLockMode::Governance));
    assert_eq!(get_ans.object_lock_retain_until(), Some(expected_until));
    assert_eq!(get_ans.object_lock_legal_hold(), None);
}

#[test]
fn client_retention_legal_hold_and_erase_version() {
    let mut r = rig(1);
    r.lanes[0].server.enable_object_lock(None);
    let t0 = r.lanes[0].io.unix_secs();

    let mut buf = r.buffer();
    fill(&mut buf, 2);
    let gov_ret = Retention::new(ObjectLockMode::Governance, t0 + 120);
    let lock = ObjectLock::new()
        .with_retention(Some(gov_ret))
        .with_legal_hold(Some(LegalHold::On));
    let put = Put::default().with_object_lock(lock);
    let (r_put, buf) = r.run(r.client.put("doc", buf, LEN, &put, once()));
    let ver = answered(&r_put).version();

    let (r_ret, buf) = r.run(
        r.client
            .get_object_retention("doc", ver.as_ref(), buf, once()),
    );
    let ans = answered(&r_ret);
    assert_eq!(ans.status(), 200);
    assert_eq!(
        Retention::parse(&buf.as_slice()[..ans.body_len() as usize]).unwrap(),
        Some(gov_ret)
    );

    // LegalHold::On blocks erase_version even with bypass_governance = true.
    let blocked = answered(&r.run(r.client.erase_version("doc", ver.as_ref(), true, once())));
    assert_eq!(blocked.status(), 403);

    // LegalHold Off -> erase still blocked by GOVERNANCE without bypass -> bypass clears retention.
    let (r_lh_off, buf) =
        r.run(
            r.client
                .put_object_legal_hold("doc", ver.as_ref(), LegalHold::Off, buf, once()),
        );
    assert_eq!(answered(&r_lh_off).status(), 200);
    let (r_lh_get, buf) = r.run(
        r.client
            .get_object_legal_hold("doc", ver.as_ref(), buf, once()),
    );
    let lh_ans = answered(&r_lh_get);
    assert_eq!(
        LegalHold::parse_xml(&buf.as_slice()[..lh_ans.body_len() as usize]).unwrap(),
        LegalHold::Off
    );

    assert_eq!(
        answered(&r.run(r.client.erase_version("doc", ver.as_ref(), false, once()))).status(),
        403
    );

    let (r_clear, buf) =
        r.run(
            r.client
                .put_object_retention("doc", ver.as_ref(), None, true, buf, once()),
        );
    assert_eq!(answered(&r_clear).status(), 200);
    let (r_gone, _buf) = r.run(
        r.client
            .get_object_retention("doc", ver.as_ref(), buf, once()),
    );
    assert_eq!(answered(&r_gone).status(), 404);

    // Unversioned erase creates delete marker; versioned erase deletes version.
    let marker = answered(&r.run(r.client.erase_version("doc", None, false, once())));
    assert_eq!(marker.status(), 204);
    assert_eq!(
        answered(&r.run(r.client.head("doc", &Expect::default(), once()))).status(),
        404
    );
    assert_eq!(
        answered(&r.run(r.client.erase_version("doc", ver.as_ref(), false, once()))).status(),
        204
    );
}

#[test]
fn client_undersized_scratch_buffer_returns_error_too_long() {
    let tiny_limits = Limits::BASE
        .with_sockets_max(4)
        .with_buffers(1)
        .with_buffer_size(32)
        .with_small_buffers(CONNS)
        .with_small_buffer_size(HEAD_MAX)
        .with_ops_max(16);
    let mut io = SimIo::new(tiny_limits, 77, Faults::default());
    let cfg = Config::new(
        longshore_s3::s3::Vendor::S3,
        "bucket.objects.test".into(),
        "us-test-1".into(),
        Credentials::new("AKIDEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY").unwrap(),
        http_config(1, tiny_limits.buffers(), 1 << 40),
        Endpoint::Fixed(ADDR),
    );
    let layout = Layout::new(2, BufId::new(0), 1, TOKEN_BASE, 10 * MS);
    let (mut worker, lane) = Worker::new(&mut io, S3::new(cfg), layout).unwrap();
    worker.start(&mut io);
    let client = unsafe { Client::over(vec![lane]) };

    let mut cx = Context::from_waker(Waker::noop());
    let Poll::Ready(buf) = pin!(client.buffer()).poll(&mut cx) else {
        panic!("expected free buffer");
    };
    let lock_cfg = ObjectLockConfiguration::enabled(None);
    let Poll::Ready((r1, buf)) =
        pin!(client.put_object_lock_configuration(&lock_cfg, buf, once())).poll(&mut cx)
    else {
        panic!("expected synchronous TooLong");
    };
    assert_eq!(r1, Err(Error::TooLong));

    let ret = Retention::new(ObjectLockMode::Governance, 1_800_000_000);
    let Poll::Ready((r2, buf)) =
        pin!(client.put_object_retention("k", None, Some(&ret), false, buf, once())).poll(&mut cx)
    else {
        panic!("expected synchronous TooLong");
    };
    assert_eq!(r2, Err(Error::TooLong));

    let Poll::Ready((r3, buf)) =
        pin!(client.put_object_retention("k", None, None, true, buf, once())).poll(&mut cx)
    else {
        panic!("expected synchronous TooLong");
    };
    assert_eq!(r3, Err(Error::TooLong));

    let Poll::Ready((r4, _buf)) =
        pin!(client.put_object_legal_hold("k", None, LegalHold::On, buf, once())).poll(&mut cx)
    else {
        panic!("expected synchronous TooLong");
    };
    assert_eq!(r4, Err(Error::TooLong));
}

#[cfg(test)]
struct RoutedLockRig {
    io: SimIo,
    worker: Worker,
    origin: Server,
    shard: Server,
    out: Completions,
    client: Client,
}

#[cfg(test)]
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

#[cfg(test)]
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

#[cfg(test)]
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
}

#[test]
fn object_lock_operations_bypass_cache_shard_to_origin() {
    let mut r = RoutedLockRig::new();
    let until = r.io.unix_secs() + 600;
    let mut buf = r.buffer();
    fill(&mut buf, 4);

    // Put with ObjectLock bypasses cache shard.
    let ret = Retention::new(ObjectLockMode::Governance, until);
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
    assert_eq!(initial.status(), 200);
    assert_eq!(initial.object_lock_mode(), None);
    assert_eq!(r.shard.requests(), 1);
    assert_eq!(r.origin.requests(), 0);

    let acknowledge_notice = |r: &mut RoutedLockRig| {
        assert_eq!(r.worker.route().unwrap().untold(), 1);
        r.shard
            .script(Behavior::Raw(b"HTTP/1.1 204 No Content\r\n\r\n"));
        r.wait(100 * MS);
        assert_eq!(r.worker.route().unwrap().untold(), 0);
    };

    let mut buf = r.buffer();
    fill(&mut buf, 7);
    let ret = Retention::new(ObjectLockMode::Governance, until);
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
    assert_eq!(r.worker.route().unwrap().untold(), 1);
    let shard_before = r.shard.requests();
    let after_put = answered(&r.run(r.client.head("k", &Expect::default(), once())));
    assert_eq!(r.shard.requests(), shard_before);
    assert_eq!(
        after_put.object_lock_mode(),
        Some(ObjectLockMode::Governance)
    );
    assert_eq!(after_put.object_lock_retain_until(), Some(until));
    assert_eq!(after_put.object_lock_legal_hold(), Some(LegalHold::On));
    acknowledge_notice(&mut r);

    let (lh_res, buf) =
        r.run(
            r.client
                .put_object_legal_hold("k", ver.as_ref(), LegalHold::Off, buf, once()),
        );
    assert_eq!(answered(&lh_res).status(), 200);
    let shard_before = r.shard.requests();
    let after_lh = answered(&r.run(r.client.head("k", &Expect::default(), once())));
    assert_eq!(r.shard.requests(), shard_before);
    assert_eq!(after_lh.object_lock_legal_hold(), Some(LegalHold::Off));
    acknowledge_notice(&mut r);

    let (ret_res, buf) =
        r.run(
            r.client
                .put_object_retention("k", ver.as_ref(), None, true, buf, once()),
        );
    assert_eq!(answered(&ret_res).status(), 200);
    let shard_before = r.shard.requests();
    let after_ret = answered(&r.run(r.client.head("k", &Expect::default(), once())));
    assert_eq!(r.shard.requests(), shard_before);
    assert_eq!(after_ret.object_lock_mode(), None);
    acknowledge_notice(&mut r);

    let erase_res = answered(&r.run(r.client.erase_version("k", None, false, once())));
    assert_eq!(erase_res.status(), 204);
    let shard_before = r.shard.requests();
    let after_erase = answered(&r.run(r.client.head("k", &Expect::default(), once())));
    assert_eq!(r.shard.requests(), shard_before);
    assert_eq!(after_erase.status(), 404);
    acknowledge_notice(&mut r);

    let cfg = ObjectLockConfiguration::enabled(None);
    let (put_cfg, buf) = r.run(r.client.put_object_lock_configuration(&cfg, buf, once()));
    assert_eq!(answered(&put_cfg).status(), 200);
    let (get_cfg, mut buf) = r.run(r.client.get_object_lock_configuration(buf, once()));
    assert_eq!(answered(&get_cfg).status(), 200);
    assert_eq!(r.worker.route().unwrap().untold(), 0);

    fill(&mut buf, 8);
    let comp =
        ObjectLock::new().with_retention(Some(Retention::new(ObjectLockMode::Compliance, until)));
    let (comp_put, _buf) = r.run(r.client.put(
        "locked",
        buf,
        LEN,
        &Put::default().with_object_lock(comp),
        once(),
    ));
    let comp_ver = answered(&comp_put).version();
    acknowledge_notice(&mut r);

    let refused = answered(&r.run(r.client.erase_version(
        "locked",
        comp_ver.as_ref(),
        true,
        once(),
    )));
    assert_eq!(refused.status(), 403);
    assert_eq!(r.worker.route().unwrap().untold(), 0);
}
