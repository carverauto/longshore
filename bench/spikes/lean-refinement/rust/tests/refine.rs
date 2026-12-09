// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The Rust machine held to the Lean model, which is the source:
//!
//! 1. the chart Rust dispatches is the chart the theorems are proved over:
//!    `src/chart.rs` is what `lake exe emit` prints from `Chart.lean`;
//! 2. stateright explores every step of the Rust machine within bounds and
//!    records each as a trace line;
//! 3. the compiled Lean model replays the trace: from the abstraction of each
//!    state before, it must take the branch Rust took and reach the
//!    abstraction of the state after. The deliberate bug must be caught so.

use lean_refinement_spike::chart::{Primary, State};
use lean_refinement_spike::primary::{Core, Ev, Sig};
use lean_refinement_spike::trace;
use stateright::{Checker, Model, Property};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

fn lean_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../lean")
}

/// `lake build`, once a process: the proofs checked, `emit` and `replay`
/// compiled.
fn lake_build() {
    static BUILT: OnceLock<bool> = OnceLock::new();
    let ok = *BUILT.get_or_init(|| {
        let lean = lean_dir();
        Command::new("lake")
            .arg("build")
            .current_dir(&lean)
            .status()
            .is_ok_and(|s| s.success())
    });
    assert!(
        ok,
        "lake build failed in {}: a proof or a program",
        lean_dir().display()
    );
}

#[test]
fn the_rust_chart_is_generated_from_the_lean_chart() {
    lake_build();
    let out = Command::new(lean_dir().join(".lake/build/bin/emit"))
        .output()
        .expect("emit");
    let text = String::from_utf8(out.stdout).expect("utf-8");
    let kept = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/chart.rs");
    if std::env::var("LONGSHORE_REDRAW").as_deref() == Ok("1") {
        std::fs::write(&kept, &text).expect("write chart.rs");
    }
    let on_disk = std::fs::read_to_string(&kept).unwrap_or_default();
    assert!(
        on_disk == text,
        "{} is not what `lake exe emit` prints; LONGSHORE_REDRAW=1 writes it",
        kept.display()
    );
}

type St = (Primary, Core);

/// The Rust machine as a stateright model; every step it takes is recorded.
struct Explore {
    bug: bool,
    max_op: u64,
    seen: Mutex<HashSet<(St, Ev)>>,
    lines: Mutex<Vec<String>>,
    /// The events each state offered: every one must have been replayed.
    offered: Mutex<HashMap<St, usize>>,
}

impl Explore {
    fn new(bug: bool, max_op: u64) -> Self {
        Explore {
            bug,
            max_op,
            seen: Mutex::new(HashSet::new()),
            lines: Mutex::new(Vec::new()),
            offered: Mutex::new(HashMap::new()),
        }
    }
}

fn ev(sig: Sig) -> Ev {
    Ev {
        sig,
        who: 0,
        op: 0,
        flushed: 0,
        reachable: 0,
    }
}

impl Model for Explore {
    type State = St;
    type Action = Ev;

    fn init_states(&self) -> Vec<St> {
        let mut core = Core {
            bug: self.bug,
            ..Core::default()
        };
        let m = Primary::start(&mut core);
        vec![(m, core)]
    }

    fn actions(&self, state: &St, actions: &mut Vec<Ev>) {
        let start = actions.len();
        self.offer(&state.1, actions);
        self.offered
            .lock()
            .expect("offered")
            .insert(state.clone(), actions.len() - start);
    }

    fn next_state(&self, before: &St, e: Ev) -> Option<St> {
        let (mut m, mut core) = before.clone();
        let taken = m.dispatch(&mut core, &e);
        if self.seen.lock().expect("seen").insert((before.clone(), e)) {
            let line = trace::line((before.0, &before.1), &e, taken, (m, &core));
            self.lines.lock().expect("lines").push(line);
        }
        Some((m, core))
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            // An `always` property keeps the checker exploring to the end:
            // with only `sometimes` ones, it stops once each has an example.
            Property::always(
                "the commit number stays within what was prepared",
                |_, (_, c): &St| c.committed <= c.prepared,
            ),
            Property::sometimes("fast mode is reached", |_, (m, _): &St| {
                m.leaf() == State::fast
            }),
            Property::sometimes("something is committed", |_, (_, c): &St| c.committed > 0),
        ]
    }
}

impl Explore {
    /// Every event the machine can be given in `core`'s state.
    fn offer(&self, core: &Core, actions: &mut Vec<Ev>) {
        if core.prepared < self.max_op {
            actions.push(ev(Sig::SUBMIT));
        }
        // Reports of any op, the future included, from both backups and
        // from an index that is no backup.
        for who in 0..3 {
            for op in 0..=self.max_op {
                for flushed in 0..=self.max_op {
                    actions.push(Ev {
                        who,
                        op,
                        flushed,
                        ..ev(Sig::PREPARE_OK)
                    });
                }
            }
        }
        for op in 0..=self.max_op {
            actions.push(Ev {
                op,
                ..ev(Sig::FLUSHED)
            });
        }
        actions.push(ev(Sig::PEER_MISSED));
        actions.push(Ev {
            reachable: 2,
            ..ev(Sig::PEER_BACK)
        });
        actions.push(Ev {
            reachable: 3,
            ..ev(Sig::PEER_BACK)
        });
    }
}

/// Explore, write the trace, and replay it with the compiled Lean model:
/// the replay's exit status and what it printed.
fn explore_and_replay(bug: bool, name: &str) -> (bool, String) {
    lake_build();
    let lean = lean_dir();

    let started = Instant::now();
    let model = Explore::new(bug, 3);
    let checker = model.checker().spawn_bfs().join();
    checker.assert_properties();
    let states = checker.unique_state_count();
    let lines = std::mem::take(&mut *checker.model().lines.lock().expect("lines"));
    let explored = started.elapsed();
    let offered: usize = checker
        .model()
        .offered
        .lock()
        .expect("offered")
        .values()
        .sum();
    assert_eq!(
        lines.len(),
        offered,
        "every event of every state reached is replayed, or the check is not exhaustive"
    );

    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.trace"));
    std::fs::write(&path, lines.join("\n") + "\n").expect("write trace");

    let replayed = Instant::now();
    let out = Command::new(lean.join(".lake/build/bin/replay"))
        .arg(&path)
        .output()
        .expect("replay");
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    println!(
        "{name}: {states} states, {} steps explored in {:?}; replayed in {:?}\n{text}",
        lines.len(),
        explored,
        replayed.elapsed()
    );
    (out.status.success(), text)
}

#[test]
fn the_rust_machine_refines_the_lean_model() {
    let (ok, text) = explore_and_replay(false, "refines");
    assert!(
        ok,
        "the Lean model rejected a step of the Rust machine:\n{text}"
    );
}

#[test]
fn a_deliberate_bug_is_caught() {
    let (ok, text) = explore_and_replay(true, "mutant");
    assert!(
        !ok,
        "the bug (guarded mode committing from memory) was not caught:\n{text}"
    );
    assert!(
        text.contains("MISMATCH"),
        "the replay did not name the step:\n{text}"
    );
}
