// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A history of the calls threads make, judged against a sequential
//! reference by `ultrastate_sweep`'s linearizability tester: the history is
//! consistent when some order of its calls, each run alone on the
//! reference at a point between its start and its end, gives every result
//! that was observed.
//!
//! The tester sits behind a std `Mutex`. Under `loom`, which runs one
//! thread at a time and does not see std primitives, recording adds no
//! interleavings.
//!
//! The mailbox, the S3 client and the cache each hold the same copy: a
//! published crate's tests are packaged with it and cannot name another
//! crate's files.

use core::fmt::Debug;
use std::sync::{Arc, Mutex};
use ultrastate_sweep::{ConsistencyTester, LinearizabilityTester, SequentialSpec};

/// The calls of one run, by thread.
pub struct History<S: SequentialSpec> {
    tester: Mutex<LinearizabilityTester<usize, S>>,
}

impl<S> History<S>
where
    S: SequentialSpec + Clone + Debug,
    S::Op: Clone + Debug,
    S::Ret: Clone + Debug,
{
    /// An empty history of calls on `reference`, as it starts.
    pub fn new(reference: S) -> Arc<History<S>> {
        Arc::new(History {
            tester: Mutex::new(LinearizabilityTester::new(reference)),
        })
    }

    /// Thread `thread` begins `op`.
    pub fn invoke(&self, thread: usize, op: S::Op) {
        let mut t = self.tester.lock().expect("history");
        let _: &mut LinearizabilityTester<usize, S> = t
            .on_invoke(thread, op)
            .expect("one call at a time on each thread");
    }

    /// Thread `thread`'s call returned `ret`.
    pub fn returned(&self, thread: usize, ret: S::Ret) {
        let mut t = self.tester.lock().expect("history");
        let _: &mut LinearizabilityTester<usize, S> = t
            .on_return(thread, ret)
            .expect("a call in flight on this thread");
    }

    /// Thread `thread` makes `op` by running `call`, which returns what the
    /// caller gets and what the reference should have returned.
    pub fn record<R>(&self, thread: usize, op: S::Op, call: impl FnOnce() -> (R, S::Ret)) -> R {
        self.invoke(thread, op);
        let (got, ret) = call();
        self.returned(thread, ret);
        got
    }

    /// Fail unless some order of the calls gives what was observed.
    pub fn assert_consistent(&self) {
        let t = self.tester.lock().expect("history");
        assert!(
            t.is_consistent(),
            "no order of these calls, one at a time on the reference, gives what was observed: {t:?}"
        );
    }
}
