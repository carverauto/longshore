## 1. Chooser in the simulator
- [x] 1.1 `sim::choose`: `Chooser { Seeded(Prng), Scripted(Script) }`, `Fault`, `Kind` (`Pick`, `Size`, `Odds`), `Asked`, `Decision`; `Seeded` draws exactly as `Prng` does
- [x] 1.2 Replace `Prng` with `Chooser` in `Virtual`, the disk (`disk.rs`, `disk_dirs.rs`, `disk_faults.rs`, `disk_log_read.rs`, `disk_types.rs`) and the packet link; tag every draw with its fault or kind (a rewrite that checks every site's count, then fails on any untagged draw)
- [x] 1.3 Every existing seeded test passes unedited (1417 passed, 0 failed), and the draws are the same: each generator's seed, number of calls and a hash of every call's kind, argument and result, logged on old and new code twice each, agree for all 9,460 generators of tests that repeat themselves; the 13 that differ come from three tests that vary between runs of the same code (fresh property seeds, TLS randomness)
- [x] 1.4 `Script`: preallocated answers, fault budget spent by every fault (`free` exempts one), no decision for a rate of zero, a spent budget or a single outcome, boundary answers for `Size`, the overrun record; `SimIo::with_chooser`, `SimIo::chooser`
- [x] 1.5 Tests (`sim_choose`, 15): seeded draws as `Prng`; answers in order and recorded; rate zero not asked; sizes and odds; spent budget; free fault; list runs out; out-of-range answer refused; same list, same run; another list, another run; fault turned off; no faults; empty list; budget never exceeded

## 2. Digest
- [x] 2.1 `sim::digest`: `Digester` (two 64-bit lanes, a `Hasher`), `Digest` trait, `digest_of`, compiled only with `sim` or in tests
- [x] 2.2 `Digest` for `SimIo` (`Engine<Virtual>`), the disk, the receive area, packets and the chooser included
- [x] 2.3 Tests (`sim_digest`, 9): same run; one byte waiting to be received; one byte in a buffer; bytes already received; time; same state by two orders of delivery; a script's place and its budget; a seeded chooser's place; the digester's lengths, orders and lanes. Same script ends in the same digest (`sim_choose`). `cargo build -p longshore_common` without `sim` compiles neither
- [x] 2.4 Field-list check, at compile time: the hand-written digests destructure `Engine`, `Virtual` and `SimSock` without `..`, so an added field fails to build; derived ones take every field

## 3. Explorer
- [x] 3.0 Verify the stateright and `loom` assumptions against their source and with throwaway tests; results in `design.md` under "Verified behaviour"
- [x] 3.1 Fix the timeout and `is_done()` defects in the fork (`marvin-hansen/stateright` `b6b1686`, CHANGES `51e6125`), with regression tests; `stateright` in `[workspace.dependencies]` follows the fork's `master` (`Cargo.lock` holds the commit); check on a scratch crate that `cargo package` drops the git dev-dependency
- [x] 3.2 `crates/longshore_common/tests/explore/`: `Scenario`, `Stepped`, `Seen`, `Bounds`, `State`; `Hash` over `quiet`, `since`, `next` and `seen` only; the `Model` impl with replay, `cut` at `steps_max`, cycle detection along the path, and the properties (one per invariant and case, by index, up to 16 each, plus finished, no cycle and settled); no `within_boundary`; `stateright` in `longshore_common`'s `[dev-dependencies]`
- [x] 3.3 Merge audit: shared map of first prefixes, `audit_runs` and `audit_steps`, the horizon counted from the merge point, continuations from `Script::beyond`, failure report with both lists
- [x] 3.4 Bounds to checker: `timeout`, `target_state_count`, `threads`; after `join`: the audit, then broken properties, then coverage, then cases never reached
- [x] 3.5 Reports: bounds, size abstraction, states, deepest list, time, fingerprint collision estimate; a broken property rerun on one thread with `finish_when(AnyOf)` for the shortest answers (which needed the fork to keep the first discovery: `e13b7d8`)
- [x] 3.6 Replay helper: `replay_broken(&scenario, &answers)` names what the state those answers lead to breaks, with the scripted chooser and no checker
- [x] 3.7 Self-tests (`sim_explore`, 11) on a toy counter: covered and merged; invariant broken with the shortest answers, replayed; stuck at the end; a cycle, replayed; a cut at `steps_max`; the timeout on one thread; the state limit; a case never reached; a field left out of the digest caught by the audit; a clean replay; a sampled run reported as sampled
- [x] 3.8 Package check: `scripts/check-package-dev-deps.sh` packages the workspace together, as it is released, and fails if the manifest inside the `.crate` of any crate that names `stateright` still does; a step in `ci.yml`'s check job

## 4. HTTP pool pilot
- [x] 4.1 `sim` feature on `longshore_http_client` (and on `longshore_stream` for `Stream`); `stateright` and the crate itself (with `sim`) in its `[dev-dependencies]`; `Hash` for `Client`, `Server`, `Stream` and the data they hold, the hand-written ones naming every field; `Client::phases` and `Client::dead_buffers` / `Server::dead_buffers`, `sim`-only. The server's `requests` count is digested, since it goes into the ids it writes
- [x] 4.2 `http_explore`, a test binary of its own without the allocation guard, with its own constants (the scenario has its own topology), rather than moving `tests/http/common`'s
- [x] 4.3 Scenario (`tests/http/explore/pool.rs`, `pool_step.rs`): two connections, three requests (`PUT /a`, `PUT /b`, `GET /a`) against the in-tree server, one tick per step with a heartbeat driving timeouts, faults and fault kinds a parameter
- [x] 4.4 Six invariants, the settled end, and eight coverage cases, required as a set: the six one fault reaches, or all eight
- [x] 4.5 Mutant `http_idle_after_body_reset` found, as "a connection whose request failed is not used again unopened", with answers that replay; a run stopped by a broken invariant is no longer also judged an unsettled end
- [x] 4.6 Measured (table in `design.md`): incidental state left out of the digests, an order budget (`Script::orders`, `Bounds::orders`), and the bounds set from the measurements
- [x] 4.7 No failure of the client or server found within the bounds; nothing to replay or fix

## 5. Mailbox
- [x] 5.1 Reference model with the properties of the spec (`tests/mailbox/reference.rs`, checked by `mailbox_reference`: 331,955 states); mutant `mailbox_answer_before_free` found
- [x] 5.2 `sim` feature on `longshore_mailbox`; `Hash for Receiver` over the queue, the free stack and the cells, without ring positions, wakers or the waiter queue
- [x] 5.3 Real mailbox on one thread (`mailbox_explore`): 383,181 states, results the reference's in every order; mutant `mailbox_double_stop` found; `Bounds::repeats_allowed` for a driver that chooses each call
- [x] 5.4 `SequentialSpec` for the mailbox, and one for the S3 client's calls; `History` recorder in `tests/explore/`
  - [x] the queue's spec (`tests/mailbox/seq.rs`) and `History` (`tests/explore/history.rs`); `tests/mailbox/seq_check.rs` shows the spec refuses histories the queue cannot give
  - [x] the slots' (`tests/mailbox/seq_slots.rs`), over any number of mailboxes, with a call recorded as two operations that both span it, on its thread and a shadow thread; `tests/mailbox/seq_slots_check.rs` shows it refuses histories the slots cannot give
  - [x] the S3 client's (`tests/client/model/spec.rs`): what a caller can see of the lanes, with each lane's failure recorded by its I/O thread; `tests/client/spec_check.rs` shows it refuses histories the client cannot give
- [x] 5.5 Record every call in the `loom` tests of `tests/mailbox/model.rs` and `model/slots.rs` and assert `is_consistent()`
  - [x] `model.rs`: the ten queue tests
  - [x] `model/slots.rs`: the seven slot tests, through `model/slots_record.rs`
- [x] 5.6 The same for `longshore_s3/tests/client/model.rs`: the ten client tests, every history consistent
- [x] 5.7 Check that recording leaves the number of interleavings unchanged (`recording_a_history_adds_no_interleavings`)
- [x] 5.8 Each inconsistent history decided: fixed in code, or the semantics written into `core-mailbox` and the reference
  - [x] the queue's: `try_recv` may find nothing while a send is being written or a drop is not yet seen (design, "The queue's histories")

## 6. Running it
- [x] 6.1 `scripts/test-explore.sh`, with `--mutants` and `--full`, in release; the heavy explorations are `ignore`d in debug builds so that the workspace tests stay as fast as they were; runs on macOS (checked) and Linux
- [x] 6.2 CI job `explore` in `ci.yml` beside `model`: `scripts/test-explore.sh --mutants`, 30 minutes
- [x] 6.3 `openspec/project.md` testing strategy: the explorations, the chooser, the mutants, and the `loom` tests' judged histories
- [x] 6.4 `cargo fmt`; clippy with `--all-features` and `--no-default-features`, and under `--cfg longshore_model`; `scripts/license-headers.py --check`; `cargo tree` shows `stateright` in no crate's normal dependencies
