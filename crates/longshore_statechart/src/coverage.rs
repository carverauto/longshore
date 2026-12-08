// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A coverage run (contract S4): the models of one machine run one after
//! another in a process of their own, the machine's counters read after
//! each and cleared, each model's counts and their union written as the
//! machine's drawing with counts, and the run failed when a row it names
//! was not taken.

use crate::counts::Counts;
use crate::cover::{Cover, COVER_ON};
use crate::draw::{draw, View};
use crate::graph::Graph;
use crate::Tran;
use std::path::PathBuf;

/// A coverage run of the machine whose graph and counters it holds.
#[derive(Debug)]
pub struct Coverage<'a, const R: usize, const U: usize> {
    machine: &'a str,
    graph: &'a Graph<R>,
    cover: &'a Cover<R, U>,
    dir: PathBuf,
    all: Counts,
    failed: String,
    only: Vec<String>,
    ran: usize,
}

/// The options of the test harness that take a value of their own.
const VALUED: [&str; 7] = [
    "--test-threads",
    "--skip",
    "--color",
    "--format",
    "--logfile",
    "--shuffle-seed",
    "-Z",
];

impl<'a, const R: usize, const U: usize> Coverage<'a, R, U> {
    /// A run of `machine`, the name its files bear, with its `graph` and
    /// its counters `cover`, writing into `dir`: build output, not kept
    /// with the sources.
    #[must_use]
    pub fn new(
        machine: &'a str,
        graph: &'a Graph<R>,
        cover: &'a Cover<R, U>,
        dir: impl Into<PathBuf>,
    ) -> Self {
        let mut failed = String::new();
        if !COVER_ON {
            failed.push_str("longshore_statechart is built without its feature `cover`\n");
        }
        Coverage {
            machine,
            graph,
            cover,
            dir: dir.into(),
            all: Counts::default(),
            failed,
            only: Vec::new(),
            ran: 0,
        }
    }

    /// With the run's own arguments (`std::env::args().skip(1)`): the
    /// models named are the only ones run, and every model with none
    /// named. The options a test harness takes are passed over, so that
    /// `cargo test` may hand the run what it hands every test target.
    #[must_use]
    pub fn only(mut self, args: impl IntoIterator<Item = String>) -> Self {
        let mut valued = false;
        for arg in args {
            let named = !valued && !arg.starts_with('-');
            // An option's value is no option, even one that reads as one
            // (`--skip --format`): what follows it is not a value.
            valued = !valued && VALUED.contains(&arg.as_str());
            if named {
                self.only.push(arg);
            }
        }
        self
    }

    /// Run the model `model`, unless the run's arguments name others:
    /// the counters cleared, `run` to its end, with every thread of its
    /// checker joined, the counters read and cleared again. What it took
    /// is written to `<machine>.<model>.cover.txt` and returned; each
    /// row of `named` that it did not take fails the run.
    pub fn model(&mut self, model: &str, named: &[Tran], run: impl FnOnce()) -> Option<Counts> {
        if !self.only.is_empty() && !self.only.iter().any(|m| m == model) {
            return None;
        }
        self.ran += 1;
        self.cover.reset();
        run();
        let counts = self.cover.read(self.graph);
        self.cover.reset();
        for &tran in named {
            let counted = self
                .graph
                .rows()
                .get(tran.row() as usize)
                .is_some_and(crate::Row::counted);
            if !counted {
                // A choice's head, an entry or an exit: never counted.
                let label = self.graph.label(tran);
                self.failed
                    .push_str(&format!("{model}: `{label}` has no counter\n"));
            } else if counts.taken(tran) == 0 {
                let label = self.graph.label(tran);
                self.failed
                    .push_str(&format!("{model}: `{label}` was not taken\n"));
            }
        }
        self.write(&format!("{}.{model}.cover.txt", self.machine), &counts);
        self.all.add(&counts);
        Some(counts)
    }

    /// Write the machine's drawing with `counts` to the file `name`.
    fn write(&mut self, name: &str, counts: &Counts) {
        let path = self.dir.join(name);
        let drawn = draw(self.graph.rows(), &View::new().counts(counts));
        let written =
            std::fs::create_dir_all(&self.dir).and_then(|()| std::fs::write(&path, drawn));
        if let Err(e) = written {
            self.failed.push_str(&format!("{}: {e}\n", path.display()));
        }
    }

    /// End the run: the union of what its models took is written to
    /// `<machine>.cover.txt` and returned.
    ///
    /// # Errors
    /// A line for each named row a model did not take or that has no
    /// counter, and for each file that could not be written; one if
    /// nothing was counted, the feature `cover` being off; and one if no
    /// model ran, none having the name the run was asked for.
    pub fn finish(mut self) -> Result<Counts, String> {
        if self.ran == 0 {
            self.failed.push_str("no model ran\n");
        }
        let all = std::mem::take(&mut self.all);
        self.write(&format!("{}.cover.txt", self.machine), &all);
        if self.failed.is_empty() {
            Ok(all)
        } else {
            Err(self.failed)
        }
    }
}
