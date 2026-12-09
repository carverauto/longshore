# Spike: a Lean model as the source, the Rust machine held to it

Dec 9, 2026. A minimal working example of linking a protocol proved in Lean to
its Rust implementation, built on what longshore already has
(`longshore_statechart` and stateright) and on Lean, with nothing else: no
compiler driver, no pinned nightly, no particular target. It replaces the
approach of Google's Anneal, rejected the same day (it captures compiler
output for x86-64 Linux only, refuses Rosetta, and cannot take closures,
function pointers or statics, which `statechart!` uses).

## The direction: from Lean to Rust

The Lean side is the source, and nothing proved is derived from Rust:

```
lean/Spike/Chart.lean   the chart, written by hand from the protocol
lean/Spike/Model.lean   what each guard and action means; one step as an
                        interpreter of the chart's rows
lean/Spike/Proofs.lean  theorems over every run, no bounds
        │
        │ lake exe emit
        ▼
rust/src/chart.rs       the `signals!` and `statechart!` declarations,
                        generated, committed, held fresh by a test
rust/src/primary.rs     the data and the code of the guards and actions
        │
        │ stateright explores every step; each is written to a trace
        ▼
lake exe replay         the compiled Lean model judges every step
```

- **Structure, by generation.** The Rust dispatch runs the chart the theorems
  are proved over: `rust/src/chart.rs` is what `lake exe emit` prints, and the
  test `the_rust_chart_is_generated_from_the_lean_chart` fails if it is not.
  Building the Rust crate never needs Lean.
- **The code of guards and actions, by refinement checking.** stateright
  explores the Rust machine exhaustively within its bounds and writes every
  step: the leaf and abstract state before, the event, the branch taken by its
  label (`guarded.PREPARE_OK[commits_on_disks]`, as `GRAPH.label` prints it),
  the leaf and abstract state after. The Lean model, compiled, replays each:
  from the same state and event it must take the same branch and reach the
  same state. The only thing that flows from Rust to Lean is this trace, which
  the proved model judges; nothing in it is proved.
- **The theorems, without bounds**, in `Proofs.lean`, over every run of the
  model (`Reach`):
  - `committed_held_by_two`: everything committed is held by two of the three
    replicas (`f + 1`);
  - `step_keeps`: no step lowers the commit number, and every step keeps the
    order of positions;
  - `guarded_commit_on_disks`: a commit made in guarded mode is on two of the
    three disks (`add-vsr`, V6);
  - the chart's own rules, proved of its rows by `decide`: every commit sits
    under the guard that says it rises (`commits_are_guarded`), guarded mode
    never commits from memory (`guarded_never_commits_in_memory`), and the only
    action before a choice is the tally (`pre_is_tally`). The step theorems
    rest on these, not on the rows one by one, so a new row needs no new proof
    if it keeps the rules.

  `#print axioms` shows only Lean's standard axioms (`propext`, `Quot.sound`,
  and `Classical.choice` for one): no `sorry`, nothing assumed.

## The machine

A primary of a group of three deciding what it commits: in fast mode from the
replicas' memory, in guarded mode from their disks (`add-vsr`, V4 and V6),
with each backup's report clamped and only ever raised. The Rust takes the
second highest of three by sorting; the model states it as the median,
`max (min a b) (min (max a b) c)`, so the two are written independently.

## Results (Apple M3 Max, release build)

| Run | States | Steps | Explored | Replayed by Lean | Result |
|---|---|---|---|---|---|
| The implementation | 2,466 | 136,124 | 167 ms | 427 ms | 0 mismatches |
| A deliberate bug: guarded mode commits from memory | 1,054 | 58,224 | 72 ms | 190 ms | 1,712 mismatches |

The bug is caught at the first step it shows: in guarded mode, backup 0
reports op 1 held in memory and not flushed; the Rust commits it, the model
does not (`Rust took guarded.PREPARE_OK[commits_on_disks]; the model takes
guarded.PREPARE_OK[else]`).

The test asserts the exploration is exhaustive: every event of every state
reached is replayed. A first version was not: stateright stops once each
`sometimes` property has its example, and with no `always` property it
stopped after 147 states and 2,071 steps, of the 136,124 there are, and still
passed. An `always` property and the count assertion close that.

## What is proved, what is checked, what is trusted

| | How |
|---|---|
| The theorems | Proved in Lean, for every run, no bound |
| The Rust dispatch's structure is the chart proved over | Generated from it; held fresh by a test |
| `statechart!` runs a chart as the model's interpreter does | Not linked here: `longshore_statechart` holds its dispatch to an interpreter of its rows by property tests; a Lean interpreter checked against that one is the next link |
| The Rust guards' and actions' code matches the model | Checked, every step within the bounds (ops up to 3), not proved |
| The abstraction from `Core` to `Model.S` | Trusted: seven fields copied; the deliberate bug shows it does not hide a difference in commit numbers |

## Running it

Needs Rust and Lean 4.36.0 (`elan` installs it from `lean/lean-toolchain`).

```sh
cd bench/spikes/lean-refinement/rust
cargo test --release -- --nocapture --test-threads=1
```

The tests run `lake build` in `../lean` once (checking every proof and
compiling `emit` and `replay`), then explore and replay. After a change to
`Chart.lean`, `LONGSHORE_REDRAW=1 cargo test the_rust_chart` writes
`src/chart.rs` again.

## What it would take for the replica

- **The emitter, for the whole notation**: substates, entry and exit actions,
  initial transitions, nested choices. Here it emits a flat chart.
- **A Lean interpreter of hierarchical charts**, with the semantics of
  `docs/statechart.md`, checked against `longshore_statechart`'s own
  interpreter.
- **The protocol model and T1–T11 in Lean**: the large part, done in stages,
  over the replica's chart.
- **The replay inside the actor models and the stress simulator**, comparing
  each replica's step; if replaying traces proves too slow at their sizes, the
  same model compiled into a library called in process.
