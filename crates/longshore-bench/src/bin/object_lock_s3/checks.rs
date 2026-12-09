// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Live S3 Object Lock verification runner and Steps 1–2.

use super::aws::CleanupGuard;
use super::checks_compliance;
use super::checks_lock;
use longshore::client::{Budget, Buffer, Client, Error};
use longshore::store::object_lock::{
    DefaultRetention, DefaultRetentionPeriod, ObjectLockConfiguration, ObjectLockMode, Retention,
};
use longshore::store::report::{Answer, End, Expect, Put, Report, VersionId};
use std::time::{Duration, Instant};

pub(super) struct Runner<'a> {
    pub(super) client: &'a Client,
    pub(super) prefix: &'a str,
    pub(super) payload: &'a [u8],
    pub(super) digest: [u8; 32],
    pub(super) guard: &'a mut CleanupGuard,
    pub(super) passed: u32,
    pub(super) failed: u32,
}

pub(super) fn budget() -> Budget {
    Budget::once(Instant::now() + Duration::from_secs(30))
}

pub(super) fn ver_str(version: Option<&VersionId>) -> String {
    version.map_or_else(
        || "-".to_owned(),
        |v| String::from_utf8_lossy(v.as_bytes()).into_owned(),
    )
}

pub(super) fn write_payload(buf: &mut Buffer, payload: &[u8]) {
    buf.as_mut_slice()[..payload.len()].copy_from_slice(payload);
}

impl Runner<'_> {
    pub(super) fn check(&mut self, what: &str, ok: bool, detail: &str) {
        if ok {
            self.passed += 1;
            println!("PASS {what}: {detail}");
        } else {
            self.failed += 1;
            println!("FAIL {what}: {detail}");
        }
    }

    pub(super) fn expect_status(
        &mut self,
        what: &str,
        res: &Result<Report, Error>,
        want: u16,
    ) -> Option<Answer> {
        match res {
            Err(e) => {
                self.check(what, false, &format!("client error {e:?}"));
                None
            }
            Ok(report) => match report.end() {
                End::NotSent(cause) => {
                    self.check(what, false, &format!("not sent ({cause:?})"));
                    None
                }
                End::Unknown(cause) => {
                    self.check(what, false, &format!("unknown ({cause:?})"));
                    None
                }
                End::Answered(a) => {
                    let ok = a.status() == want && !a.malformed();
                    let detail = format!(
                        "status={} version={} mode={:?} retain_until={:?} legal_hold={:?} \
                         body_len={} malformed={} sent={} unanswered={}",
                        a.status(),
                        ver_str(a.version().as_ref()),
                        a.object_lock_mode(),
                        a.object_lock_retain_until(),
                        a.object_lock_legal_hold(),
                        a.body_len(),
                        a.malformed(),
                        report.sent(),
                        report.unanswered(),
                    );
                    self.check(what, ok, &detail);
                    ok.then_some(a)
                }
            },
        }
    }

    pub(super) fn expect_code(&mut self, what: &str, res: &Result<Report, Error>, want: u16) {
        let _: Option<Answer> = self.expect_status(what, res, want);
    }

    pub(super) fn no_fabricated_lock(&mut self, what: &str, a: &Answer) {
        let clean = a.object_lock_mode().is_none()
            && a.object_lock_retain_until().is_none()
            && a.object_lock_legal_hold().is_none();
        self.check(
            what,
            clean,
            &format!(
                "mode={:?} retain_until={:?} legal_hold={:?}",
                a.object_lock_mode(),
                a.object_lock_retain_until(),
                a.object_lock_legal_hold()
            ),
        );
    }

    fn step1_initial_config(&mut self, buf: Buffer) -> Buffer {
        let (res, next_buf) = self
            .client
            .get_object_lock_configuration(buf, budget())
            .wait();
        if let Some(a) = self.expect_status("step1 get_object_lock_configuration", &res, 200) {
            let xml = &next_buf.as_slice()[..a.body_len() as usize];
            match ObjectLockConfiguration::parse(xml) {
                Ok(cfg) => {
                    let ok = cfg.is_enabled() && cfg.default_retention().is_none();
                    self.check(
                        "step1 config enabled without default retention",
                        ok,
                        &format!(
                            "enabled={} default={:?}",
                            cfg.is_enabled(),
                            cfg.default_retention()
                        ),
                    );
                }
                Err(e) => self.check("step1 parse config", false, &format!("{e:?}")),
            }
        }
        next_buf
    }

    fn step2_default_retention(&mut self, mut buf: Buffer) -> Buffer {
        let Some(dr) =
            DefaultRetention::new(ObjectLockMode::Governance, DefaultRetentionPeriod::Days(1))
        else {
            self.check("step2 DefaultRetention::new", false, "returned None");
            return buf;
        };
        let cfg = ObjectLockConfiguration::enabled(Some(dr));
        {
            let (put_cfg, next_buf) = self
                .client
                .put_object_lock_configuration(&cfg, buf, budget())
                .wait();
            buf = next_buf;
            self.expect_code(
                "step2 put_object_lock_configuration (GOVERNANCE 1d)",
                &put_cfg,
                200,
            );
        }
        {
            let (get_cfg, next_buf) = self
                .client
                .get_object_lock_configuration(buf, budget())
                .wait();
            buf = next_buf;
            if let Some(a) = self.expect_status("step2 readback object lock config", &get_cfg, 200)
            {
                let xml = &buf.as_slice()[..a.body_len() as usize];
                let parsed = ObjectLockConfiguration::parse(xml);
                self.check(
                    "step2 config matches 1d GOVERNANCE",
                    parsed == Ok(cfg),
                    &format!("{parsed:?}"),
                );
            }
        }
        let key = format!("{}/default-gov", self.prefix);
        write_payload(&mut buf, self.payload);
        let opts = Put::default().with_no_clobber(true);
        let (put_res, next_buf) = self
            .client
            .put(&key, buf, self.payload.len(), &opts, budget())
            .wait();
        buf = next_buf;
        let version = self
            .expect_status("step2 put without explicit lock headers", &put_res, 200)
            .and_then(|a| {
                self.no_fabricated_lock("step2 put Answer does not fabricate lock headers", &a);
                a.version()
            });
        self.verify_and_clear_default_gov(&key, version.as_ref(), buf)
    }

    fn verify_and_clear_default_gov(
        &mut self,
        key: &str,
        version: Option<&VersionId>,
        mut buf: Buffer,
    ) -> Buffer {
        let expect = Expect::default().with_version(version.copied());
        let head_res = self.client.head(key, &expect, budget()).wait();
        if let Some(a) = self.expect_status("step2 head default-retention object", &head_res, 200) {
            let ok = a.object_lock_mode() == Some(ObjectLockMode::Governance)
                && a.object_lock_retain_until().is_some();
            self.check(
                "step2 head inherited GOVERNANCE default retention",
                ok,
                &format!(
                    "mode={:?} retain_until={:?}",
                    a.object_lock_mode(),
                    a.object_lock_retain_until()
                ),
            );
        }
        {
            let (ret_res, next_buf) = self
                .client
                .get_object_retention(key, version, buf, budget())
                .wait();
            buf = next_buf;
            if let Some(a) = self.expect_status("step2 get_object_retention", &ret_res, 200) {
                let xml = &buf.as_slice()[..a.body_len() as usize];
                let ok = Retention::parse(xml)
                    .ok()
                    .flatten()
                    .is_some_and(|r| r.mode() == ObjectLockMode::Governance);
                self.check(
                    "step2 retention XML confirms GOVERNANCE",
                    ok,
                    &format!("bytes={}", a.body_len()),
                );
            }
        }
        {
            let cleared = ObjectLockConfiguration::enabled(None);
            let (clr_res, next_buf) = self
                .client
                .put_object_lock_configuration(&cleared, buf, budget())
                .wait();
            buf = next_buf;
            self.expect_code("step2 clear bucket default retention", &clr_res, 200);
        }
        let del_no_bypass = self
            .client
            .erase_version(key, version, false, budget())
            .wait();
        self.expect_code("step2 erase without bypass refused", &del_no_bypass, 403);
        let del_bypass = self
            .client
            .erase_version(key, version, true, budget())
            .wait();
        self.expect_code("step2 erase with bypass_governance=true", &del_bypass, 204);
        buf
    }
}

pub(super) fn run_all(
    client: &Client,
    prefix: &str,
    payload: &[u8],
    digest: [u8; 32],
    guard: &mut CleanupGuard,
) -> (u32, u32) {
    let mut runner = Runner {
        client,
        prefix,
        payload,
        digest,
        guard,
        passed: 0,
        failed: 0,
    };
    let buf = client.buffer_blocking();
    let buf = runner.step1_initial_config(buf);
    let buf = runner.step2_default_retention(buf);
    let (buf, v_crc, v_sha, retain_until) =
        checks_compliance::step3_compliance_puts(&mut runner, buf);
    let buf = checks_compliance::step4_compliance_refusals(
        &mut runner,
        buf,
        v_crc.as_ref(),
        retain_until,
    );
    let buf = checks_lock::step5_governance_and_legal_hold(&mut runner, buf);
    let buf = checks_lock::step5_governance_retention_bypass(&mut runner, buf);
    drop(buf);
    checks_lock::step6_wait_and_delete_compliance(
        &mut runner,
        v_crc.as_ref(),
        v_sha.as_ref(),
        retain_until,
    );
    (runner.passed, runner.failed)
}
