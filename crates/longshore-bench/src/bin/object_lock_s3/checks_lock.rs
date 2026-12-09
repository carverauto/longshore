// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Live S3 Object Lock verification Steps 5–6: GOVERNANCE + LegalHold
//! enforcement, and COMPLIANCE expiry cleanup.

use super::checks::{budget, write_payload, Runner};
use super::unix_now;
use longshore::client::Buffer;
use longshore::store::object_lock::{LegalHold, ObjectLock, ObjectLockMode, Retention};
use longshore::store::report::{End, Expect, Put, VersionId};
use longshore::store::s3::Checksum;
use std::time::Duration;

fn verify_hold_on_headers(
    r: &mut Runner<'_>,
    key: &str,
    version: Option<&VersionId>,
    gov_until: u64,
    mut buf: Buffer,
) -> Buffer {
    let expect = Expect::default().with_version(version.copied());
    let head_res = r.client.head(key, &expect, budget()).wait();
    if let Some(a) = r.expect_status("step5 head GOVERNANCE + LegalHold::On", &head_res, 200) {
        let ok = a.object_lock_mode() == Some(ObjectLockMode::Governance)
            && a.object_lock_retain_until() == Some(gov_until)
            && a.object_lock_legal_hold() == Some(LegalHold::On);
        r.check(
            "step5 head confirms GOVERNANCE + LegalHold::On",
            ok,
            &format!(
                "mode={:?} retain_until={:?} legal_hold={:?}",
                a.object_lock_mode(),
                a.object_lock_retain_until(),
                a.object_lock_legal_hold()
            ),
        );
    }
    let (lh_res, next_buf) = r
        .client
        .get_object_legal_hold(key, version, buf, budget())
        .wait();
    buf = next_buf;
    if let Some(a) = r.expect_status("step5 get_object_legal_hold (On)", &lh_res, 200) {
        let xml = &buf.as_slice()[..a.body_len() as usize];
        r.check(
            "step5 legal hold XML parsed as On",
            LegalHold::parse_xml(xml) == Ok(LegalHold::On),
            &format!("{:?}", LegalHold::parse_xml(xml)),
        );
    }
    buf
}

fn clear_hold_and_erase(
    r: &mut Runner<'_>,
    key: &str,
    version: Option<&VersionId>,
    mut buf: Buffer,
) -> Buffer {
    {
        let (lh_off, next_buf) = r
            .client
            .put_object_legal_hold(key, version, LegalHold::Off, buf, budget())
            .wait();
        buf = next_buf;
        r.expect_code("step5 put_object_legal_hold(Off)", &lh_off, 200);
        if let Some(v) = version {
            r.guard
                .clear_legal_hold_tracked(key, &String::from_utf8_lossy(v.as_bytes()));
        }
    }
    {
        let (lh_get, next_buf) = r
            .client
            .get_object_legal_hold(key, version, buf, budget())
            .wait();
        buf = next_buf;
        if let Some(a) = r.expect_status("step5 get_object_legal_hold (Off)", &lh_get, 200) {
            let xml = &buf.as_slice()[..a.body_len() as usize];
            r.check(
                "step5 legal hold parsed as Off",
                LegalHold::parse_xml(xml) == Ok(LegalHold::Off),
                &format!("{:?}", LegalHold::parse_xml(xml)),
            );
        }
    }
    let del_ok = r.client.erase_version(key, version, true, budget()).wait();
    r.expect_code(
        "step5 erase after LegalHold::Off with bypass=true",
        &del_ok,
        204,
    );
    buf
}

pub(super) fn step5_governance_and_legal_hold(r: &mut Runner<'_>, mut buf: Buffer) -> Buffer {
    let gov_until = unix_now() + 300;
    let key = format!("{}/governance-hold", r.prefix);
    write_payload(&mut buf, r.payload);
    let lock = ObjectLock::new()
        .with_retention(Some(Retention::new(ObjectLockMode::Governance, gov_until)))
        .with_legal_hold(Some(LegalHold::On));
    let opts = Put::default()
        .with_checksum(Checksum::Compute)
        .with_object_lock(lock);
    let version = {
        let (put_res, next_buf) = r
            .client
            .put(&key, buf, r.payload.len(), &opts, budget())
            .wait();
        buf = next_buf;
        r.expect_status("step5 put GOVERNANCE + LegalHold::On", &put_res, 200)
            .and_then(|a| {
                r.no_fabricated_lock("step5 put Answer no lock fabrication", &a);
                a.version()
            })
    };
    if let Some(ref v) = version {
        r.guard.track_legal_hold(
            key.clone(),
            String::from_utf8_lossy(v.as_bytes()).into_owned(),
        );
    }
    buf = verify_hold_on_headers(r, &key, version.as_ref(), gov_until, buf);

    let del_blocked = r
        .client
        .erase_version(&key, version.as_ref(), true, budget())
        .wait();
    r.expect_code(
        "step5 erase with bypass=true blocked by LegalHold::On",
        &del_blocked,
        403,
    );
    clear_hold_and_erase(r, &key, version.as_ref(), buf)
}

pub(super) fn step5_governance_retention_bypass(r: &mut Runner<'_>, mut buf: Buffer) -> Buffer {
    let gov_until = unix_now() + 300;
    let key = format!("{}/governance-only", r.prefix);
    write_payload(&mut buf, r.payload);
    let lock = ObjectLock::new()
        .with_retention(Some(Retention::new(ObjectLockMode::Governance, gov_until)));
    let opts = Put::default()
        .with_checksum(Checksum::Compute)
        .with_object_lock(lock);
    let version = {
        let (put_res, next_buf) = r
            .client
            .put(&key, buf, r.payload.len(), &opts, budget())
            .wait();
        buf = next_buf;
        r.expect_status("step5b put GOVERNANCE (no legal hold)", &put_res, 200)
            .and_then(|a| a.version())
    };
    {
        let (clr_no_bypass, next_buf) = r
            .client
            .put_object_retention(&key, version.as_ref(), None, false, buf, budget())
            .wait();
        buf = next_buf;
        r.expect_code(
            "step5b clear GOVERNANCE without bypass refused",
            &clr_no_bypass,
            403,
        );
    }
    {
        let (clr_bypass, next_buf) = r
            .client
            .put_object_retention(&key, version.as_ref(), None, true, buf, budget())
            .wait();
        buf = next_buf;
        r.expect_code("step5b clear GOVERNANCE with bypass=true", &clr_bypass, 200);
    }
    let del_plain = r
        .client
        .erase_version(&key, version.as_ref(), false, budget())
        .wait();
    r.expect_code(
        "step5b erase after GOVERNANCE retention cleared",
        &del_plain,
        204,
    );
    buf
}

pub(super) fn step6_wait_and_delete_compliance(
    r: &mut Runner<'_>,
    v_crc: Option<&VersionId>,
    v_sha: Option<&VersionId>,
    retain_until: u64,
) {
    let now = unix_now();
    let wait_until = retain_until.saturating_add(3);
    if now < wait_until {
        let secs = wait_until - now;
        println!("step6: waiting {secs}s until COMPLIANCE retention expires...");
        std::thread::sleep(Duration::from_secs(secs));
    }
    for (name, ver) in [("compliance-crc64", v_crc), ("compliance-sha256", v_sha)] {
        let key = format!("{}/{name}", r.prefix);
        let mut res = r.client.erase_version(&key, ver, false, budget()).wait();
        let mut retries = 0u32;
        while retries < 5
            && matches!(&res, Ok(rep) if matches!(rep.end(), End::Answered(a) if a.status() == 403))
        {
            retries += 1;
            std::thread::sleep(Duration::from_secs(2));
            res = r.client.erase_version(&key, ver, false, budget()).wait();
        }
        r.expect_code(&format!("step6 erase expired {name}"), &res, 204);
    }
}
