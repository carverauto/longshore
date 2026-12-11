// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The merge audit. Two lists of answers that reach the same quiet digest
//! are merged into one state, which is sound only if the digest holds
//! everything that changes what happens next. The first time a digest is
//! reached by a second list, both lists are continued with the same
//! answers, and their quiet points must agree from there on. A field left
//! out of a digest, or two states whose digests collide, shows up here.

use super::replay::follow;
use super::scenario::Scenario;
use std::collections::HashMap;
use std::sync::Mutex;

/// What a digest was first reached by, and whether a second list has been
/// audited against it.
struct First {
    prefix: Vec<u16>,
    audited: bool,
}

/// The digests seen so far and what the audit found, shared by the
/// checker's threads.
pub struct Audit {
    seen: Mutex<HashMap<u128, First>>,
    found: Mutex<Vec<String>>,
}

impl Audit {
    pub fn new() -> Audit {
        Audit {
            seen: Mutex::new(HashMap::new()),
            found: Mutex::new(Vec::new()),
        }
    }

    /// What the audit found: each a description of two lists that were
    /// merged and then behaved differently.
    pub fn found(&self) -> Vec<String> {
        self.found.lock().expect("audit").clone()
    }

    /// `prefix` reached the quiet point whose digest is `quiet`.
    pub fn merged<S: Scenario>(&self, scenario: &S, quiet: u128, prefix: &[u16]) {
        let first = {
            let mut seen = self.seen.lock().expect("audit");
            let entry = seen.entry(quiet).or_insert_with(|| First {
                prefix: prefix.to_vec(),
                audited: false,
            });
            if entry.audited || entry.prefix == prefix {
                return;
            }
            entry.audited = true;
            entry.prefix.clone()
        };
        let bounds = scenario.bounds();
        for run in 0..bounds.audit_runs() {
            // The first run answers 0 throughout; the others are seeded.
            let beyond = (run > 0).then_some(u64::from(run));
            let steps = bounds.audit_steps();
            let (merge_a, a) = follow(scenario, &first, beyond, steps);
            let (merge_b, b) = follow(scenario, prefix, beyond, steps);
            if (merge_a, &a) != (merge_b, &b) {
                let differ = a
                    .iter()
                    .zip(&b)
                    .position(|(x, y)| x != y)
                    .unwrap_or(a.len().min(b.len()));
                self.found.lock().expect("audit").push(format!(
                    "the lists {first:?} and {prefix:?} reach one digest ({quiet:#x}) \
                     but differ {differ} quiet points later when both are continued \
                     with {} (merge points {merge_a:#x}, {merge_b:#x}; {} and {} quiet \
                     points followed)",
                    beyond.map_or("zeros".to_string(), |s| format!("answers seeded {s}")),
                    a.len(),
                    b.len(),
                ));
                return;
            }
        }
    }
}
