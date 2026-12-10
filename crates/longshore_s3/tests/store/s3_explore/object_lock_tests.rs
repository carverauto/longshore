// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Explorations and deterministic scripted checks for S3 Object Lock.

use super::{ObjectLocks, World};
use crate::explore::{explore, Bounds, Scenario, Stepped};
use longshore_common::sim::choose::Chooser;
use longshore_common::sim::digest::Digester;
use longshore_s3::report::End;
use longshore_s3::s3::Outcome;
use std::time::Duration;

fn bounds(faults: u32) -> Bounds {
    Bounds::new()
        .faults(faults)
        .orders(0)
        .timeout(Duration::from_secs(900))
        .states(2_000_000_000)
}

fn locks(bad: u32, faults: u32) -> ObjectLocks {
    ObjectLocks::new(bad, bounds(faults))
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn compliance_lock_survives_faults_and_lost_answers() {
    let report = explore(&locks(2, 1));
    assert!(report.states > 1_000, "{report}");
}

#[test]
fn scripted_apply_then_close_and_503_keep_compliance_lock_intact() {
    // Answers order in `ObjectLocks`: [GetConfig, PutCompliance, ClearRetention, EraseVersion, GetVerify].
    let scenario = ObjectLocks::new(2, bounds(0)).with_faults(longshore_common::sim::Faults::NONE);
    for answers in [
        &[0u16, 3, 0, 1, 0][..], // ApplyThenClose on Put, 503 on EraseVersion
        &[1u16, 1, 3, 3, 0][..], // 503 on GetConfig & Put, ApplyThenClose on Clear & Erase
        &[0u16, 2, 1, 0, 0][..], // CloseBeforeResponse on Put, 503 on ClearRetention
    ] {
        let mut w: World = scenario.build(Chooser::scripted(scenario.bounds().script(answers)));
        while scenario.step(&mut w) == Stepped::Going {}
        let (submitted, done, broken) = w.report();
        assert!(broken.is_none(), "{answers:?}: {broken:?} ({done:?})");
        assert_eq!(submitted.len(), 5);
        assert_eq!(done.len(), 5);
        assert!(matches!(
            done[4].outcome(),
            Outcome::Report(r) if matches!(r.end(), End::Answered(a) if a.status() == 200)
        ));
    }
}

#[test]
fn one_list_gives_one_digest_and_another_list_another() {
    let scenario = locks(1, 1);
    let digest = |answers: &[u16]| {
        let mut w = scenario.build(Chooser::scripted(scenario.bounds().script(answers)));
        let _: Stepped = scenario.step(&mut w);
        let mut d = Digester::new();
        scenario.digest(&w, &mut d);
        d.digest()
    };
    let (normal, retry) = (digest(&[0]), digest(&[1]));
    assert_eq!(normal, digest(&[0]));
    assert_ne!(normal, retry);
}
