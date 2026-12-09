# Change: Charts proved in Lean, and the Rust machines held to them

## Why
`longshore_statechart` gives a machine one declaration in Rust, and
stateright explores the real code within bounds. That shows a protocol's
theorems hold for every run up to the bounds, never beyond them. A Lean
proof holds for every run, but a proof is only worth what links it to the
code that ships, and the tools that try to link Lean to compiled Rust
(Anneal, rejected on 2026-12-09) are tied to one target and refuse the
constructs `statechart!` uses. The spike `bench/spikes/lean-refinement/`
showed a simpler link built on what longshore has: the chart written in
Lean, proved there, the Rust declaration generated from it, and every step
of the Rust machine replayed against the Lean model. This change makes that
link a part of `longshore_statechart`, for any machine of the workspace,
and makes counting cheap enough for explorations at scale.

## What Changes
- **A chart written in Lean** (`crates/longshore_statechart/lean/`, the Lake
  package `LongshoreStatechart`): the notation as Lean data, with every
  construct `statechart!` takes, and its rules as a decidable predicate.
- **Its semantics in Lean**: one event's run to completion as an interpreter
  of the chart (lookup through parents, `pass`, exits, the action, entries,
  initial transitions, shallow and deep history), returning the outcome's
  label, the actions run in order, and the leaf after.
- **The declaration generated from Lean**: `lake exe emit` prints a chart's
  `signals!` and `statechart!` declarations; the file is committed, a test
  holds it to what the emitter prints, and building the Rust crate never
  needs Lean. Charts declared in Rust keep working unchanged.
- **The macro's dispatch held to the Lean semantics**: random walks of the
  crate's test machines, written in Lean and emitted, dispatched in Rust
  with recorded guard answers, and replayed by the Lean interpreter, which
  must run the same actions in the same order, take the same outcome and
  reach the same leaf and history.
- **Refinement of a proved model**: a trace of steps (state before, event,
  outcome, outputs, state after, each through the application's
  abstraction), written by the Rust side and judged by a generic Lean replay
  over the application's model; a run counts what it offered and what it
  replayed, and fails unless they are equal.
- **Domains generated from Lean**: every value's domain declared in Lean
  with a lower and an upper bound and a predicate in a small predicate
  language, generated as a Rust newtype whose only constructor checks it;
  a domain bounded by another value as a token minted by that value and
  carrying its identity, within a fixed outer domain; related fields as a
  record whose constructor checks the relation.
- **Functions generated from Lean**: functions between domains written in
  a small expression language, generated as Rust only with Lean's proofs
  that the result lands in its domain and no intermediate value overflows
  its representation, so they hold for every input; `Option` where a
  result can leave its domain; `From` only where Lean proves one domain
  within another.
- **What a replay establishes, stated exactly**: for a deterministic step,
  an exhaustive exploration is a proof by exhaustion within its bounds,
  given the trusted base; beyond them evidence, strengthened by generated
  states at the domains' edges, except for code that only copies, compares
  and checks values, for which small values stand for all.
- **Counting at scale**: coverage counters sharded per thread and summed
  when read; no counting in explored builds (`--cfg longshore_explore`).
  Measured on 2026-12-09: with one shared table a dispatch costs 317 ns at
  eight threads against 0.93 ns without counting; counters alone, a shard a
  thread, cost 1.2 ns a count at eight threads against 215 ns shared.
- **Not in this change**: the replica's model and its theorems, which
  `add-vsr` takes on with this machinery; proofs of liveness; replaying
  in process through a compiled Lean library, which comes only if a
  measured trace replay proves too slow.

## Impact
- Affected specs: `statecharts` (ADDED: a chart written in Lean, the
  declaration generated from it, the dispatch held to the Lean semantics,
  domains generated from Lean, functions generated from Lean;
  MODIFIED: coverage outside the machine's state), `model-checking`
  (ADDED: refinement of a proved model; MODIFIED: diagnostics omitted from
  explored builds).
- Affected code: `crates/longshore_statechart` (its counters, a history
  accessor, a trace writer, tests), the new `crates/longshore_statechart/lean/`,
  `docs/statechart.md`, CI (a pinned Lean toolchain, `lake build`),
  `scripts/test-explore.sh`.
- Used by: `add-vsr`, whose replica's chart is written in Lean and whose
  theorems T1 to T11 are proved there (amended with this change).
- Builds on: `bench/spikes/lean-refinement/` (the evidence) and the archived
  `add-statechart` (the contract S0 to S6 this change extends).
