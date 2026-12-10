// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Stage-2 black-box acceptance tests for S3 Object Lock on [`Client`]:
//! configuration, retention, legal hold, versioned delete, `Error::TooLong`,
//! and cache `Route` bypass/invalidation over simulated workers.

#[cfg(test)]
#[path = "../store/common/mod.rs"]
mod common;
#[cfg(test)]
mod object_lock_cache;
#[cfg(test)]
mod rig;

use common::*;
use longshore_s3::client::{Budget, Client, Error, Layout, Worker};
use longshore_s3::object_lock::{
    DefaultRetention, DefaultRetentionPeriod, LegalHold, ObjectLock, ObjectLockConfiguration,
    ObjectLockMode, Retention,
};
use longshore_s3::report::{Answer, End, Expect, Put, Report};
use rig::*;
use std::future::Future;
use std::pin::pin;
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
    let gov_ret = Retention::new(ObjectLockMode::Governance, t0 + 120).unwrap();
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

    let ret = Retention::new(ObjectLockMode::Governance, 1_800_000_000).unwrap();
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
