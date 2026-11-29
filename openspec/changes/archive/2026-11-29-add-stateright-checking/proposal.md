# Change: Check the real state machines exhaustively with stateright

## Why
The `loom` tests run scenarios picked by hand: two threads, queues of one
or two, at most two preemptions. They explore every interleaving of those
scenarios and nothing else, so a bug that needs a third caller or an
operation nobody thought to combine is never reached. The protocol state
machines fare no better: the simulator tries seeded random faults, which
finds common failures and misses rare ones. Neither can say that every
case within a stated bound was tried.

## What Changes
- The simulator's random decisions (faults, delays, the order of a tick's
  completions, partial transfers) go through a chooser. The seeded chooser
  draws exactly as `Prng` does today, so existing seeds keep their trace
  hashes; a scripted chooser takes its answers from a list and records how
  many answers each decision had.
- A stateright `Model` that drives the real code: a state is the list of
  answers given so far together with a digest of the real machine and
  simulator; an action answers the next decision; `next_state` replays the
  real code from the start. States with the same digest are merged, so the
  search covers each distinct state once.
- Each explored machine provides a digest of its state. A merge audit
  checks during every run that states merged by digest behave alike.
- Properties are checked against the real state: safety with `always`,
  progress as `always` on the states where nothing is left to choose,
  and coverage with `sometimes`. A `sometimes` property that is never
  reached fails the run.
- A failure is reported as its list of answers, and that list replays as an
  ordinary test.
- Pilot: the plain HTTP/1.1 connection pool (`longshore_http_client`)
  under connect refusals, resets, short sends, partial receives, delays and
  reordering, within a stated budget of faults.
- A stateright reference model of the mailbox hand-off (queue, slots,
  waiters, stop, close, detach), checked exhaustively within stated bounds.
  The `loom` tests record what they observe and are judged against that
  reference by stateright's linearizability tester. `loom` stays the
  tool for the atomics and memory orderings themselves.

## Impact
- Affected specs: `model-checking` (new), `io-backends`, `core-mailbox`
- Affected code: `longshore_common::sim` (chooser, simulator digest),
  `longshore_http_client` (digest of the pool, under `sim`), the
  stateright adapter as test-support code in
  `longshore_common/tests/explore/`, tests in
  `longshore_http_client` and `longshore_mailbox`, a script
  `scripts/test-explore.sh`, and the testing strategy in
  `openspec/project.md`
- Dependencies: `stateright` from the fork
  `github.com/marvin-hansen/stateright`, following its `master` branch
  (the commit held by `Cargo.lock`) and
  named only under `[dev-dependencies]` (left out of published
  manifests). The fork carries fixes for stateright 0.31.0's timeout and
  `is_done()` defects. Nothing on the data path changes (first principle
  7 does not apply).
- First principles: the chooser and digests are compiled only for the
  simulator (`sim`); production builds are unchanged.
