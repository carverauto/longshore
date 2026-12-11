// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The walk: depth first on the one world, copying a quiet point only when
//! a decision after it has answers left, or its merge audit is due.

use super::super::run::Limit;
use super::super::scenario::{Scenario, Seen, Stepped};
use super::audit::audit;
use super::{
    arena, build, digest, here, key, left, quiet_key, seen_of, step, Explore, Found, Frame, Pos,
    Snapshot, BUILD,
};
use longshore_common::io::alloc_guard::allow_alloc;
use longshore_common::sim::choose::{Decision, Script};
use std::collections::VecDeque;

/// Build the world, answering what its build asks from the queue and then
/// as the walk does, and copy it: the start of every list after those
/// answers.
fn start<S: Scenario>(scenario: &S) -> *mut S::Run {
    {
        let e = here();
        e.building = true;
        e.quiet = 0;
        e.quiets.clear();
        e.seen = Seen::new();
        e.steps = 0;
    }
    let world = build(scenario);
    let first = digest(scenario, world);
    let seen = seen_of(scenario, world);
    let e = here();
    e.building = false;
    e.since.clear();
    e.quiet = first;
    e.quiets.push(first);
    e.seen = seen;
    // The copy of the start, below every other: never dropped.
    let root = e.take_snap();
    e.snaps[root].refs = 1;
    e.resumed = Some(root);
    world
}

/// Walk the tree from the world's start to the end.
pub(super) fn run<S: Scenario>(scenario: &S) {
    let world = start(scenario);
    // Nothing here holds the explorer across a step of the world or an
    // audit, which steps it: the chooser's hook takes it during both, so it
    // is taken afresh with `here()` after each.
    loop {
        if here().found.is_some() || here().stop.is_some() {
            return;
        }
        let stops = {
            let e = here();
            e.cur_q = e.pos();
            let stops = e.seen.broken_bits() != 0 || e.steps >= e.steps_max;
            // This quiet point is copied only when it was just put back,
            // or when its merge audit is due once the step has asked its
            // first decision; a decision with answers left otherwise has
            // its quiet point brought back when it is first returned to.
            e.cur = match e.resumed.take() {
                Some(s) => Some(s),
                None if !stops && e.audit_waits() => Some(e.take_snap()),
                None => None,
            };
            stops
        };
        let go_on = if stops {
            stop_here(scenario, world)
        } else {
            {
                let e = here();
                if e.start.elapsed() > e.limit {
                    e.stop = Some(Limit::Time(e.limit));
                    return;
                }
            }
            let stepped = step(scenario, world);
            after_step(scenario, world, stepped)
        };
        if !go_on {
            return;
        }
    }
}

/// The run ends at the quiet point it is at, broken or cut off: visit its
/// end and go back. Whether there is anything left to walk.
fn stop_here<S: Scenario>(scenario: &S, world: *mut S::Run) -> bool {
    audit(scenario, world, true);
    let left = left(scenario, world);
    let e = here();
    if e.seen.broken_bits() == 0 {
        e.seen = e.seen.cut_off();
    }
    let _: bool = e.visit(None, left);
    e.release_cur();
    backtrack(scenario, world)
}

/// The world has taken a step from the quiet point the walk was at to the
/// next: audit the point if due, then go on from the new one, or go back
/// if the step merged, cycled or ended the run. Whether there is anything
/// left to walk.
fn after_step<S: Scenario>(scenario: &S, world: *mut S::Run, stepped: Stepped) -> bool {
    let at = digest(scenario, world);
    let seen = seen_of(scenario, world);
    here().steps += 1;
    if here().audit_due {
        here().audit_due = false;
        audit(scenario, world, false);
    }
    if here().dead {
        here().release_cur();
        return backtrack(scenario, world);
    }
    let cycle = {
        let e = here();
        e.seen = e.seen.then(seen);
        e.since.clear();
        let cycle = !e.repeats && e.quiets.contains(&at);
        e.quiets.push(at);
        e.quiet = at;
        e.release_cur();
        cycle
    };
    if !cycle && stepped != Stepped::Ended {
        return true;
    }
    if cycle {
        audit(scenario, world, true);
        let e = here();
        e.seen = e.seen.cycled();
    }
    let left = left(scenario, world);
    let _: bool = here().visit(None, left);
    backtrack(scenario, world)
}

/// The next answer of the deepest decision with one left: bring its quiet
/// point back, and have its step replay the answers before it and give the
/// next. False when every answer has been tried.
fn backtrack<S: Scenario>(scenario: &S, world: *mut S::Run) -> bool {
    let lead = {
        let e = here();
        loop {
            if e.found.is_some() || e.stop.is_some() {
                return false;
            }
            let Some(f) = e.frames.last() else {
                return false;
            };
            if f.next < f.answers {
                break f.lead;
            }
            let snap = f.snap;
            let _: Option<Frame> = e.frames.pop();
            if snap != BUILD {
                e.snaps[snap].refs -= 1;
            }
        }
    };
    if here().frames.last().is_some_and(|f| f.snap == BUILD) {
        return build_again(scenario, world);
    }
    if lead {
        bring_back(scenario, world);
    }
    let e = here();
    let f = e.frames.last_mut().expect("found above");
    let answer = f.next;
    f.next += 1;
    let snap = f.snap;
    e.parent = Some((f.key, answer));
    e.queue.clear();
    e.queue.extend(f.before.iter().copied());
    e.queue.push_back(answer);
    if f.next == f.answers {
        let _: Option<Frame> = e.frames.pop();
        e.snaps[snap].refs -= 1;
    }
    while e.snaps.len() > snap + 1 {
        let s = e.snaps.pop().expect("above the frame's copy");
        e.pool.push(s.bytes);
    }
    if lead {
        // The world is at the copy just taken.
        let pos = e.snaps[snap].pos;
        e.place(pos);
    } else {
        e.put_back(snap);
    }
    e.dead = false;
    e.audit_due = false;
    e.resumed = Some(snap);
    true
}

/// The next answer of a decision the world's build asked: build it again,
/// the answers before it replayed, then the next.
fn build_again<S: Scenario>(scenario: &S, world: *mut S::Run) -> bool {
    {
        let e = here();
        let f = e.frames.last_mut().expect("a frame of the build");
        let answer = f.next;
        f.next += 1;
        e.parent = Some((f.key, answer));
        e.queue.clear();
        e.queue.extend(f.before.iter().copied());
        e.queue.push_back(answer);
        if f.next == f.answers {
            let _: Option<Frame> = e.frames.pop();
        }
        while let Some(s) = e.snaps.pop() {
            e.pool.push(s.bytes);
        }
        e.path.clear();
        e.since.clear();
        e.dead = false;
        e.audit_due = false;
    }
    let again = start(scenario);
    assert_eq!(again, world, "the world built again lands where it was");
    true
}

/// Copy the quiet points of the top frame and of every frame below it that
/// waits on the same copy: put that copy back and run the steps from it
/// again, answering as the walk did, copying each of their quiet points on
/// the way. Each step the walk took is run again at most once this way.
fn bring_back<S: Scenario>(scenario: &S, world: *mut S::Run) {
    let (from, targets) = {
        let e = here();
        let anchor = e.frames.last().expect("a frame").snap;
        let mut targets: Vec<Pos> = Vec::new();
        for f in e.frames.iter().filter(|f| f.lead && f.snap == anchor) {
            if targets.last().is_none_or(|p| p.steps != f.q.steps) {
                targets.push(f.q);
            }
        }
        while e.snaps.len() > anchor + 1 {
            let s = e.snaps.pop().expect("above the copy");
            e.pool.push(s.bytes);
        }
        let from = e.snaps[anchor].pos;
        let to = targets.last().expect("the top frame").path;
        e.replay = Some(e.path[from.path..to].iter().copied().collect());
        arena::restore(&e.snaps[anchor].bytes);
        ((anchor, from.steps), targets)
    };
    let (anchor, mut steps) = from;
    for q in targets {
        while steps < q.steps {
            let _: Stepped = step(scenario, world);
            steps += 1;
        }
        let e = here();
        let s = e.take_snap_at(q);
        for f in e.frames.iter_mut() {
            if f.lead && f.snap == anchor && f.q.steps == q.steps {
                f.snap = s;
                f.lead = false;
                e.snaps[s].refs += 1;
                e.snaps[anchor].refs -= 1;
            }
        }
    }
    let e = here();
    debug_assert!(e.replay.as_ref().is_some_and(VecDeque::is_empty));
    e.replay = None;
}

/// The hook the world's chooser calls for a decision past the end of its
/// (empty) list.
pub(super) fn branch(decision: Decision, script: &Script) -> u16 {
    let left = (script.budget(), script.orders_left());
    // The explorer's own bookkeeping, outside the world: neither in its
    // arena nor under a seal the world's step may be in.
    arena::off(|| allow_alloc(|| here().branch(decision, left)))
}

impl Explore {
    fn branch(&mut self, decision: Decision, left: (u32, Option<u32>)) -> u16 {
        if let Some(c) = self.check.as_mut() {
            return c.decide(decision, left, &self.succ);
        }
        if let Some(f) = self.follow.as_mut() {
            return f.answer(decision);
        }
        if let Some(replay) = self.replay.as_mut() {
            return replay.pop_front().unwrap_or(0);
        }
        if let Some(a) = self.queue.pop_front() {
            self.give(a);
            return a;
        }
        if self.dead {
            return 0;
        }
        // The first decision after a quiet point: every list that reaches
        // the point passes here, so its audit is due once the step is over.
        let first_after_quiet = self.since.is_empty() && !self.building;
        let go_on = self.visit(Some(decision), left);
        if first_after_quiet {
            self.audit_due = true;
            self.due_key = self.last_key;
        }
        if !go_on {
            self.dead = true;
            return 0;
        }
        self.parent = Some((self.last_key, 0));
        if decision.answers() > 1 {
            // Without a copy of its quiet point, the frame waits on the
            // copy below it, the top one.
            let (snap, lead) = match self.cur {
                _ if self.building => (BUILD, false),
                Some(s) => (s, false),
                None => (self.snaps.len() - 1, true),
            };
            if snap != BUILD {
                self.snaps[snap].refs += 1;
            }
            self.frames.push(Frame {
                key: self.last_key,
                snap,
                lead,
                q: self.cur_q,
                before: self.since.clone(),
                answers: decision.answers(),
                next: 1,
            });
        }
        self.give(0);
        0
    }

    fn give(&mut self, answer: u16) {
        self.path.push(answer);
        self.since.push(answer);
        self.seen = Seen::new();
    }

    pub(super) fn pos(&self) -> Pos {
        Pos {
            path: self.path.len(),
            quiets: self.quiets.len(),
            quiet: self.quiet,
            seen: self.seen,
            steps: self.steps,
        }
    }

    fn take_snap(&mut self) -> usize {
        let pos = self.pos();
        self.take_snap_at(pos)
    }

    /// Copy the world, which stands at `pos`.
    fn take_snap_at(&mut self, pos: Pos) -> usize {
        let mut bytes = self.pool.pop().unwrap_or_default();
        arena::save(&mut bytes);
        self.bytes_most = self.bytes_most.max(bytes.len());
        self.snaps_taken += 1;
        self.snap_bytes += bytes.len() as u64;
        self.snaps.push(Snapshot {
            bytes,
            pos,
            refs: 0,
        });
        self.snaps.len() - 1
    }

    /// Drop the copies on top that no decision needs any more.
    fn release(&mut self, snap: usize) {
        while self.snaps.len() > snap && self.snaps.last().is_some_and(|s| s.refs == 0) {
            let s = self.snaps.pop().expect("checked");
            self.pool.push(s.bytes);
        }
    }

    /// Drop the copy of the quiet point just stepped from, if no decision
    /// needs it any more.
    fn release_cur(&mut self) {
        if let Some(s) = self.cur.take() {
            self.release(s);
        }
    }

    /// Whether the merge audit of the quiet point the walk is at is due if
    /// its step asks a decision: another list reached it first, and it has
    /// not been audited.
    fn audit_waits(&self) -> bool {
        self.firsts
            .get(&quiet_key(self.quiet))
            .is_some_and(|f| !f.audited && f.prefix != self.path)
    }

    fn put_back(&mut self, snap: usize) {
        arena::restore(&self.snaps[snap].bytes);
        let pos = self.snaps[snap].pos;
        self.place(pos);
    }

    /// Set the walk to where it stood at `pos`, on the path it is on.
    fn place(&mut self, pos: Pos) {
        self.path.truncate(pos.path);
        self.quiets.truncate(pos.quiets);
        self.quiet = pos.quiet;
        self.seen = pos.seen;
        self.steps = pos.steps;
        self.since.clear();
    }

    /// Visit the state the walk is at: whether to go on from it.
    fn visit(&mut self, next: Option<Decision>, left: (u32, Option<u32>)) -> bool {
        self.generated += 1;
        if self.generated >= self.states_max {
            self.stop = Some(Limit::States(self.states_max as usize));
            return false;
        }
        self.deepest = self.deepest.max(self.path.len() as u64 + 1);
        let key = key(self.quiet, &self.since, next, self.seen, left);
        self.last_key = key;
        if let Some(edge) = self.parent.take() {
            let _: Option<u64> = self.succ.insert(edge, key);
        }
        let steps_left = u64::from(self.steps_max.saturating_sub(self.steps));
        match self.visited.get_mut(&key) {
            Some(had) if *had >= steps_left => return false,
            Some(had) => *had = steps_left,
            None => {
                let _: Option<u64> = self.visited.insert(key, steps_left);
                self.states += 1;
            }
        }
        self.judge(next.is_some());
        self.found.is_none()
    }

    fn judge(&mut self, asks: bool) {
        let seen = self.seen;
        self.reached |= u64::from(seen.reached_bits());
        let settled = asks
            || seen.is_cut()
            || seen.is_cycle()
            || seen.broken_bits() != 0
            || seen.is_settled();
        let broken = if seen.is_cut() {
            Some(0)
        } else if seen.is_cycle() {
            Some(1)
        } else if !settled {
            Some(2)
        } else if seen.broken_bits() != 0 {
            Some(3 + seen.broken_bits().trailing_zeros() as usize)
        } else {
            None
        };
        if let Some(i) = broken {
            debug_assert!(i < 3 + self.invariants);
            if self.found.is_none() {
                self.found = Some((Found::Broken(i), self.path.clone()));
            }
        }
    }
}
