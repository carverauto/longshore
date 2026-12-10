// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Live S3 Object Lock verification Steps 3–4: `COMPLIANCE` retention puts
//! (CRC-64/NVME and caller-supplied SHA-256), readback verification without
//! header fabrication, and active `COMPLIANCE` delete/shorten/switch refusals.

use super::checks::{budget, write_payload, Runner};
use super::die::OrDie;
use super::unix_now;
use longshore::client::Buffer;
use longshore::store::object_lock::{ObjectLock, ObjectLockMode, Retention};
use longshore::store::report::{Expect, Put, VersionId};
use longshore::store::s3::Checksum;

fn verify_compliance_readback(
    r: &mut Runner<'_>,
    label: &str,
    key: &str,
    version: Option<&VersionId>,
    retain_until: u64,
    want_sha256: Option<[u8; 32]>,
    mut buf: Buffer,
) -> Buffer {
    let expect = Expect::default().with_version(version.copied());
    let head_res = r.client.head(key, &expect, budget()).wait();
    if let Some(a) = r.expect_status(&format!("{label} head"), &head_res, 200) {
        let lock_ok = a.object_lock_mode() == Some(ObjectLockMode::Compliance)
            && a.object_lock_retain_until() == Some(retain_until)
            && a.object_lock_legal_hold().is_none();
        let sha_ok = want_sha256.is_none_or(|d| a.sha256() == Some(d));
        r.check(
            &format!("{label} head headers exact"),
            lock_ok && sha_ok,
            &format!(
                "mode={:?} retain_until={:?} sha256_ok={sha_ok}",
                a.object_lock_mode(),
                a.object_lock_retain_until()
            ),
        );
    }
    let (get_res, next_buf) = r.client.get(key, None, &expect, buf, budget()).wait();
    buf = next_buf;
    if let Some(a) = r.expect_status(&format!("{label} get"), &get_res, 200) {
        let body_ok = &buf.as_slice()[..a.body_len() as usize] == r.payload;
        let lock_ok = a.object_lock_mode() == Some(ObjectLockMode::Compliance)
            && a.object_lock_retain_until() == Some(retain_until)
            && a.object_lock_legal_hold().is_none();
        let sha_ok = want_sha256.is_none_or(|d| a.sha256() == Some(d));
        r.check(
            &format!("{label} get body and lock headers match"),
            body_ok && lock_ok && sha_ok,
            &format!("body_ok={body_ok} lock_ok={lock_ok} sha_ok={sha_ok}"),
        );
    }
    buf
}

fn put_compliance_variant(
    r: &mut Runner<'_>,
    label: &str,
    suffix: &str,
    checksum: Checksum,
    retain_until: u64,
    want_sha256: Option<[u8; 32]>,
    mut buf: Buffer,
) -> (Buffer, Option<VersionId>) {
    let key = format!("{}/{suffix}", r.prefix);
    write_payload(&mut buf, r.payload);
    let lock =
        ObjectLock::new().with_retention(Retention::new(ObjectLockMode::Compliance, retain_until));
    let opts = Put::default()
        .with_checksum(checksum)
        .with_object_lock(lock);
    let (put_res, next_buf) = r
        .client
        .put(&key, buf, r.payload.len(), &opts, budget())
        .wait();
    buf = next_buf;
    let version = r
        .expect_status(&format!("step3 put COMPLIANCE ({label})"), &put_res, 200)
        .and_then(|a| {
            r.no_fabricated_lock(&format!("step3 {label} put Answer no lock fabrication"), &a);
            if let Some(d) = want_sha256 {
                r.check(
                    "step3 SHA-256 header matches",
                    a.sha256() == Some(d),
                    &format!("present={}", a.sha256().is_some()),
                );
            } else {
                r.check(
                    "step3 CRC-64 header returned",
                    a.crc64().is_some(),
                    &format!("{:?}", a.crc64()),
                );
            }
            a.version()
        });
    buf = verify_compliance_readback(
        r,
        &format!("step3 {label}"),
        &key,
        version.as_ref(),
        retain_until,
        want_sha256,
        buf,
    );
    (buf, version)
}

pub(super) fn step3_compliance_puts(
    r: &mut Runner<'_>,
    buf: Buffer,
) -> (Buffer, Option<VersionId>, Option<VersionId>, u64) {
    let retain_until = unix_now() + 45;
    r.guard.set_compliance_until(retain_until);
    let (buf, v_crc) = put_compliance_variant(
        r,
        "CRC-64/NVME",
        "compliance-crc64",
        Checksum::Compute,
        retain_until,
        None,
        buf,
    );
    let (buf, v_sha) = put_compliance_variant(
        r,
        "caller SHA-256",
        "compliance-sha256",
        Checksum::Sha256(r.digest),
        retain_until,
        Some(r.digest),
        buf,
    );
    (buf, v_crc, v_sha, retain_until)
}

pub(super) fn step4_compliance_refusals(
    r: &mut Runner<'_>,
    mut buf: Buffer,
    v_crc: Option<&VersionId>,
    retain_until: u64,
) -> Buffer {
    let key = format!("{}/compliance-crc64", r.prefix);
    let del_plain = r.client.erase_version(&key, v_crc, false, budget()).wait();
    r.expect_code("step4 erase COMPLIANCE without bypass", &del_plain, 403);

    let del_bypass = r.client.erase_version(&key, v_crc, true, budget()).wait();
    r.expect_code(
        "step4 erase COMPLIANCE even with bypass=true",
        &del_bypass,
        403,
    );

    {
        let shorter = Retention::new(ObjectLockMode::Compliance, retain_until.saturating_sub(10))
            .or_die("retain-until within year 9999");
        let (put_short, next_buf) = r
            .client
            .put_object_retention(&key, v_crc, Some(&shorter), true, buf, budget())
            .wait();
        buf = next_buf;
        r.expect_code(
            "step4 shorten COMPLIANCE even with bypass=true",
            &put_short,
            403,
        );
    }
    {
        let switch_gov = Retention::new(ObjectLockMode::Governance, retain_until + 60)
            .or_die("retain-until within year 9999");
        let (put_gov, next_buf) = r
            .client
            .put_object_retention(&key, v_crc, Some(&switch_gov), true, buf, budget())
            .wait();
        buf = next_buf;
        r.expect_code("step4 switch COMPLIANCE->GOVERNANCE refused", &put_gov, 403);
    }
    {
        let (put_clr, next_buf) = r
            .client
            .put_object_retention(&key, v_crc, None, true, buf, budget())
            .wait();
        buf = next_buf;
        r.expect_code("step4 clear COMPLIANCE retention refused", &put_clr, 403);
    }
    buf
}
