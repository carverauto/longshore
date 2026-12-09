// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Stage-2 black-box acceptance and `alloc_guard` tests for S3 Object Lock on
//! [`S3`] against `SimIo` and `longshore_http_client::server::Server`.

#[cfg(test)]
mod common;
use common::*;
use longshore_s3::crypto::sha256;
use longshore_s3::object_lock::{
    write_legal_hold, write_object_lock_configuration, write_retention, DefaultRetention,
    DefaultRetentionPeriod, LegalHold, ObjectLock, ObjectLockConfiguration, ObjectLockMode,
    Retention,
};
use longshore_s3::options::Options;
use longshore_s3::report::{Answer, End, Expect, Limit, Put, VersionId};
use longshore_s3::s3::Vendor;

const ONCE: Limit = Limit::new(1, None);
const LEN: u32 = 256;

#[cfg(test)]
fn sha256_header(body: &[u8]) -> [u8; 44] {
    let mut out = [0u8; 44];
    let _: usize = longshore_crc::base64(&sha256(body), &mut out);
    out
}

#[cfg(test)]
fn lock_world(seed: u64) -> World {
    let mut w = world_with(seed, Faults::default(), 4, true);
    w.server.enable_object_lock(None);
    w.server.check_sha256(sha256_header);
    w
}

#[cfg(test)]
fn drive_sealed(w: &mut World, submit: impl FnOnce(&mut S3, &mut SimIo)) -> Answer {
    let target = w.done.len() + 1;
    let World {
        io,
        s3,
        server,
        out,
        done,
    } = w;
    sealed(|| {
        submit(s3, io);
        while done.len() < target {
            io.tick(true, out).expect("simulation deadlock");
            while let Some(c) = out.pop() {
                if c.token().get() == HEARTBEAT {
                    s3.tick(io);
                    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                        .unwrap();
                } else if !s3.on_completion(io, c) {
                    assert!(server.on_completion(io, c), "unrouted completion {c:?}");
                }
            }
            while let Some(d) = s3.poll() {
                done.push(d);
            }
        }
    });
    let Outcome::Report(rep) = done.last().unwrap().outcome() else {
        panic!("expected Outcome::Report");
    };
    let End::Answered(ans) = rep.end() else {
        panic!("expected End::Answered: {rep:?}");
    };
    ans
}

#[cfg(test)]
fn next_token(w: &World) -> u64 {
    (w.done.len() + 1) as u64
}

#[cfg(test)]
fn put_locked(w: &mut World, key: &str, pattern: u8, put: &Put, opts: Option<&Options>) -> Answer {
    w.fill_tx(LEN, pattern);
    let tok = next_token(w);
    drive_sealed(w, |s3, io| match opts {
        Some(o) => s3.put_with(io, tok, key, TX, LEN, put, o, ONCE).unwrap(),
        None => s3.put(io, tok, key, TX, LEN, put, ONCE).unwrap(),
    })
}

#[cfg(test)]
fn head_obj(w: &mut World, key: &str, ver: Option<&VersionId>) -> Answer {
    let tok = next_token(w);
    let expect = Expect::default().with_version(ver.copied());
    drive_sealed(w, |s3, io| s3.head(io, tok, key, &expect, ONCE).unwrap())
}

#[cfg(test)]
fn get_obj(w: &mut World, key: &str, ver: Option<&VersionId>) -> Answer {
    let tok = next_token(w);
    let expect = Expect::default().with_version(ver.copied());
    drive_sealed(w, |s3, io| {
        s3.get(io, tok, key, None, &expect, RX, ONCE).unwrap()
    })
}

#[cfg(test)]
fn erase_ver(w: &mut World, key: &str, ver: Option<&VersionId>, bypass: bool) -> Answer {
    let tok = next_token(w);
    drive_sealed(w, |s3, io| {
        s3.erase_version(io, tok, key, ver, bypass, ONCE).unwrap()
    })
}

#[cfg(test)]
fn put_ret(
    w: &mut World,
    key: &str,
    ver: Option<&VersionId>,
    ret: Option<&Retention>,
    bypass: bool,
) -> Answer {
    let n = write_retention(w.io.buf(TX), ret).unwrap() as u32;
    let tok = next_token(w);
    drive_sealed(w, |s3, io| {
        s3.put_object_retention(io, tok, key, ver, TX, n, bypass, ONCE)
            .unwrap()
    })
}

#[cfg(test)]
fn get_ret(w: &mut World, key: &str, ver: Option<&VersionId>) -> Answer {
    let tok = next_token(w);
    drive_sealed(w, |s3, io| {
        s3.get_object_retention(io, tok, key, ver, RX, ONCE)
            .unwrap()
    })
}

#[cfg(test)]
fn assert_lock_headers(
    ans: &Answer,
    mode: Option<ObjectLockMode>,
    until: Option<u64>,
    hold: Option<LegalHold>,
) {
    assert_eq!(ans.object_lock_mode(), mode);
    assert_eq!(ans.object_lock_retain_until(), until);
    assert_eq!(ans.object_lock_legal_hold(), hold);
    assert!(!ans.malformed());
}

#[test]
fn put_object_lock_checksums_and_non_fabrication() {
    let mut w = lock_world(1);
    let until = w.io.unix_secs() + 3600;

    // 1. COMPLIANCE + LegalHold::On with Checksum::Compute (CRC-64/NVME).
    let lock = ObjectLock::new()
        .with_retention(Some(Retention::new(ObjectLockMode::Compliance, until)))
        .with_legal_hold(Some(LegalHold::On));
    let a = put_locked(
        &mut w,
        "comp-crc",
        1,
        &Put::default().with_object_lock(lock),
        None,
    );
    assert_eq!(a.status(), 200);
    assert!(a.version().is_some());
    assert_lock_headers(&a, None, None, None);
    let h = head_obj(&mut w, "comp-crc", a.version().as_ref());
    assert_lock_headers(
        &h,
        Some(ObjectLockMode::Compliance),
        Some(until),
        Some(LegalHold::On),
    );
    let g = get_obj(&mut w, "comp-crc", a.version().as_ref());
    assert_eq!(
        (g.status(), g.body_len(), g.verified()),
        (200, LEN, Some(true))
    );
    assert_lock_headers(
        &g,
        Some(ObjectLockMode::Compliance),
        Some(until),
        Some(LegalHold::On),
    );

    // 2. GOVERNANCE (no legal hold) with Checksum::Provided.
    w.fill_tx(LEN, 2);
    let crc = longshore_crc::crc64_nvme(&w.io.buf(TX)[..LEN as usize]);
    let gov_lock =
        ObjectLock::new().with_retention(Some(Retention::new(ObjectLockMode::Governance, until)));
    let gov_put = Put::default()
        .with_checksum(Checksum::Provided(crc))
        .with_object_lock(gov_lock);
    let tok2 = next_token(&w);
    let a2 = drive_sealed(&mut w, |s3, io| {
        s3.put(io, tok2, "gov-prov", TX, LEN, &gov_put, ONCE)
            .unwrap()
    });
    assert_eq!(a2.status(), 200);
    assert_lock_headers(
        &head_obj(&mut w, "gov-prov", None),
        Some(ObjectLockMode::Governance),
        Some(until),
        None,
    );
}

#[test]
fn put_object_lock_sha256_content_md5_and_missing_checksum() {
    let mut w = lock_world(11);
    let until = w.io.unix_secs() + 3600;

    // 1. COMPLIANCE with Checksum::Sha256.
    w.fill_tx(LEN, 3);
    let sum = sha256(&w.io.buf(TX)[..LEN as usize]);
    let sha_put = Put::default()
        .with_checksum(Checksum::Sha256(sum))
        .with_object_lock(
            ObjectLock::new()
                .with_retention(Some(Retention::new(ObjectLockMode::Compliance, until))),
        );
    let tok3 = next_token(&w);
    let a3 = drive_sealed(&mut w, |s3, io| {
        s3.put(io, tok3, "comp-sha", TX, LEN, &sha_put, ONCE)
            .unwrap()
    });
    assert_eq!(a3.status(), 200);
    assert_lock_headers(
        &get_obj(&mut w, "comp-sha", None),
        Some(ObjectLockMode::Compliance),
        Some(until),
        None,
    );

    // 2. Options Content-MD5 with Checksum::None succeeds; Checksum::None alone fails 400.
    let gov_lock =
        ObjectLock::new().with_retention(Some(Retention::new(ObjectLockMode::Governance, until)));
    let md5_opts = Options::new()
        .header("content-md5", "1B2M2Y8AsgTpgAmY7PhCfg==")
        .unwrap();
    let md5_put = Put::default()
        .with_checksum(Checksum::None)
        .with_object_lock(gov_lock);
    let a4 = put_locked(&mut w, "gov-md5", 4, &md5_put, Some(&md5_opts));
    assert_eq!(a4.status(), 200);
    assert_lock_headers(
        &head_obj(&mut w, "gov-md5", None),
        Some(ObjectLockMode::Governance),
        Some(until),
        None,
    );

    let bad = put_locked(&mut w, "no-sum", 5, &md5_put, None);
    assert_eq!(bad.status(), 400);
    assert_eq!(
        w.s3.said().code().as_ref().map(|c| c.as_bytes()),
        Some(&b"InvalidRequest"[..])
    );

    // 3. Plain Put without lock headers surfaces None for all lock fields.
    let plain = put_locked(&mut w, "plain", 6, &Put::default(), None);
    assert_eq!(plain.status(), 200);
    assert_lock_headers(&head_obj(&mut w, "plain", None), None, None, None);
    assert_lock_headers(&get_obj(&mut w, "plain", None), None, None, None);
}

#[test]
fn bucket_object_lock_config_and_default_retention_inheritance() {
    let mut w = world_with(2, Faults::default(), 4, true);
    w.server.keep_versions();

    let t1 = next_token(&w);
    let missing = drive_sealed(&mut w, |s3, io| {
        s3.get_object_lock_configuration(io, t1, RX, ONCE).unwrap()
    });
    assert_eq!(missing.status(), 404);
    assert_eq!(
        w.s3.said().code().as_ref().map(|c| c.as_bytes()),
        Some(&b"ObjectLockConfigurationNotFoundError"[..])
    );

    let default_ret =
        DefaultRetention::new(ObjectLockMode::Governance, DefaultRetentionPeriod::Days(2)).unwrap();
    let cfg = ObjectLockConfiguration::enabled(Some(default_ret));
    let n = write_object_lock_configuration(w.io.buf(TX), &cfg).unwrap() as u32;
    let t2 = next_token(&w);
    assert_eq!(
        drive_sealed(&mut w, |s3, io| s3
            .put_object_lock_configuration(io, t2, TX, n, ONCE)
            .unwrap())
        .status(),
        200
    );

    let t3 = next_token(&w);
    let got_cfg = drive_sealed(&mut w, |s3, io| {
        s3.get_object_lock_configuration(io, t3, RX, ONCE).unwrap()
    });
    assert_eq!(got_cfg.status(), 200);
    assert_eq!(
        ObjectLockConfiguration::parse(&w.io.buf(RX)[..got_cfg.body_len() as usize]).unwrap(),
        cfg
    );

    let expected_until = w.io.unix_secs() + 2 * 86_400;
    assert_eq!(
        put_locked(&mut w, "inherited", 1, &Put::default(), None).status(),
        200
    );
    assert_lock_headers(
        &head_obj(&mut w, "inherited", None),
        Some(ObjectLockMode::Governance),
        Some(expected_until),
        None,
    );

    let hold_only =
        Put::default().with_object_lock(ObjectLock::new().with_legal_hold(Some(LegalHold::On)));
    assert_eq!(
        put_locked(&mut w, "hold-inherited", 2, &hold_only, None).status(),
        200
    );
    assert_lock_headers(
        &get_obj(&mut w, "hold-inherited", None),
        Some(ObjectLockMode::Governance),
        Some(expected_until),
        Some(LegalHold::On),
    );
}

#[test]
fn retention_mutations_enforce_compliance_and_governance_bypass() {
    let mut w = lock_world(3);
    let t0 = w.io.unix_secs();

    let comp_ret = Retention::new(ObjectLockMode::Compliance, t0 + 100);
    let comp_put =
        Put::default().with_object_lock(ObjectLock::new().with_retention(Some(comp_ret)));
    let cv = put_locked(&mut w, "c", 1, &comp_put, None).version();

    let got = get_ret(&mut w, "c", cv.as_ref());
    assert_eq!(got.status(), 200);
    assert_eq!(
        Retention::parse(&w.io.buf(RX)[..got.body_len() as usize]).unwrap(),
        Some(comp_ret)
    );

    // Extending COMPLIANCE succeeds; shortening/switching/clearing even with bypass=true fails 403.
    let ext = Retention::new(ObjectLockMode::Compliance, t0 + 300);
    assert_eq!(
        put_ret(&mut w, "c", cv.as_ref(), Some(&ext), false).status(),
        200
    );
    let got_ext = get_ret(&mut w, "c", cv.as_ref());
    assert_eq!(
        Retention::parse(&w.io.buf(RX)[..got_ext.body_len() as usize]).unwrap(),
        Some(ext)
    );

    let short = Retention::new(ObjectLockMode::Compliance, t0 + 150);
    let switch = Retention::new(ObjectLockMode::Governance, t0 + 400);
    for bad_ret in [Some(&short), Some(&switch), None] {
        let refused = put_ret(&mut w, "c", cv.as_ref(), bad_ret, true);
        assert_eq!(refused.status(), 403);
        assert_eq!(
            w.s3.said().code().as_ref().map(|c| c.as_bytes()),
            Some(&b"AccessDenied"[..])
        );
    }

    // GOVERNANCE requires bypass_governance = true to shorten or clear.
    let gov_ret = Retention::new(ObjectLockMode::Governance, t0 + 200);
    let gov_put = Put::default().with_object_lock(ObjectLock::new().with_retention(Some(gov_ret)));
    let gv = put_locked(&mut w, "g", 2, &gov_put, None).version();
    let gov_short = Retention::new(ObjectLockMode::Governance, t0 + 50);
    assert_eq!(
        put_ret(&mut w, "g", gv.as_ref(), Some(&gov_short), false).status(),
        403
    );
    assert_eq!(put_ret(&mut w, "g", gv.as_ref(), None, false).status(), 403);

    assert_eq!(
        put_ret(&mut w, "g", gv.as_ref(), Some(&gov_short), true).status(),
        200
    );
    assert_eq!(put_ret(&mut w, "g", gv.as_ref(), None, true).status(), 200);
    assert_eq!(get_ret(&mut w, "g", gv.as_ref()).status(), 404);
    assert_lock_headers(&head_obj(&mut w, "g", gv.as_ref()), None, None, None);
}

#[test]
fn legal_hold_blocks_deletion_even_with_bypass_or_expiry() {
    let mut w = lock_world(4);
    let t0 = w.io.unix_secs();
    let put = Put::default().with_object_lock(
        ObjectLock::new()
            .with_retention(Some(Retention::new(ObjectLockMode::Governance, t0 + 10)))
            .with_legal_hold(Some(LegalHold::On)),
    );
    let ver = put_locked(&mut w, "held", 7, &put, None).version();

    let t1 = next_token(&w);
    let got_hold = drive_sealed(&mut w, |s3, io| {
        s3.get_object_legal_hold(io, t1, "held", ver.as_ref(), RX, ONCE)
            .unwrap()
    });
    assert_eq!(got_hold.status(), 200);
    assert_eq!(
        LegalHold::parse_xml(&w.io.buf(RX)[..got_hold.body_len() as usize]).unwrap(),
        LegalHold::On
    );

    assert_eq!(erase_ver(&mut w, "held", ver.as_ref(), true).status(), 403);
    w.io.advance_secs(60);
    assert_eq!(erase_ver(&mut w, "held", ver.as_ref(), true).status(), 403);

    let n = write_legal_hold(w.io.buf(TX), LegalHold::Off).unwrap() as u32;
    let t2 = next_token(&w);
    assert_eq!(
        drive_sealed(&mut w, |s3, io| s3
            .put_object_legal_hold(io, t2, "held", ver.as_ref(), TX, n, ONCE)
            .unwrap())
        .status(),
        200
    );

    let t3 = next_token(&w);
    let now_off = drive_sealed(&mut w, |s3, io| {
        s3.get_object_legal_hold(io, t3, "held", ver.as_ref(), RX, ONCE)
            .unwrap()
    });
    assert_eq!(
        LegalHold::parse_xml(&w.io.buf(RX)[..now_off.body_len() as usize]).unwrap(),
        LegalHold::Off
    );

    assert_eq!(erase_ver(&mut w, "held", ver.as_ref(), false).status(), 204);
    assert_eq!(get_obj(&mut w, "held", ver.as_ref()).status(), 404);
}

#[test]
fn erase_version_delete_markers_and_clock_expiry() {
    let mut w = lock_world(5);
    let until = w.io.unix_secs() + 120;

    let comp_put = Put::default().with_object_lock(
        ObjectLock::new().with_retention(Some(Retention::new(ObjectLockMode::Compliance, until))),
    );
    let v1 = put_locked(&mut w, "worm", 9, &comp_put, None).version();
    let body = w.io.buf(TX)[..LEN as usize].to_vec();

    // Unversioned erase creates a delete marker, leaving v1 readable by versionId.
    let marker = erase_ver(&mut w, "worm", None, false);
    assert_eq!(marker.status(), 204);
    assert!(marker.version().is_some() && marker.version() != v1);
    assert_eq!(get_obj(&mut w, "worm", None).status(), 404);

    let g1 = get_obj(&mut w, "worm", v1.as_ref());
    assert_eq!((g1.status(), g1.body_len()), (200, LEN));
    assert_eq!(&w.io.buf(RX)[..LEN as usize], &body[..]);
    assert_lock_headers(&g1, Some(ObjectLockMode::Compliance), Some(until), None);

    assert_eq!(erase_ver(&mut w, "worm", v1.as_ref(), true).status(), 403);

    let gov_put = Put::default().with_object_lock(
        ObjectLock::new().with_retention(Some(Retention::new(ObjectLockMode::Governance, until))),
    );
    let vg = put_locked(&mut w, "gov", 10, &gov_put, None).version();
    assert_eq!(erase_ver(&mut w, "gov", vg.as_ref(), false).status(), 403);

    w.io.advance_secs(121);
    assert_eq!(erase_ver(&mut w, "worm", v1.as_ref(), false).status(), 204);
    assert_eq!(erase_ver(&mut w, "gov", vg.as_ref(), false).status(), 204);
}

#[test]
fn gcs_vendor_rejects_object_lock_operations_as_unsupported() {
    let mut io = SimIo::new(LIMITS, 6, Faults::default());
    let http = http_config(1, LIMITS.buffers(), 1 << 40);
    let mut gcs = S3::new(
        Config::new(
            Vendor::Gcs,
            "bucket.storage.test".into(),
            "auto".into(),
            Credentials::bearer("ya29.token").unwrap(),
            http,
            Endpoint::Fixed(ADDR),
        )
        .with_port(80)
        .with_requests_max(4),
    );
    gcs.start(&mut io);

    assert_eq!(
        gcs.get_object_lock_configuration(&mut io, 1, RX, ONCE),
        Err(SubmitError::Unsupported)
    );
    assert_eq!(
        gcs.put_object_lock_configuration(&mut io, 2, TX, 16, ONCE),
        Err(SubmitError::Unsupported)
    );
    assert_eq!(
        gcs.get_object_retention(&mut io, 3, "k", None, RX, ONCE),
        Err(SubmitError::Unsupported)
    );
    assert_eq!(
        gcs.put_object_retention(&mut io, 4, "k", None, TX, 16, false, ONCE),
        Err(SubmitError::Unsupported)
    );
    assert_eq!(
        gcs.get_object_legal_hold(&mut io, 5, "k", None, RX, ONCE),
        Err(SubmitError::Unsupported)
    );
    assert_eq!(
        gcs.put_object_legal_hold(&mut io, 6, "k", None, TX, 16, ONCE),
        Err(SubmitError::Unsupported)
    );
    assert_eq!(
        gcs.erase_version(&mut io, 7, "k", None, false, ONCE),
        Err(SubmitError::Unsupported)
    );
}
