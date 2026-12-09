# Change: Cores generated from proved Lean models

## Why
The algorithms and protocols at the heart of longshore (a replication
protocol, a log's life, a cache's consistency) are where a bug costs the
most and a test finds the least. Hand-written code for them can be explored
within bounds and checked against a model, but it stays hand-written: every
line is a place where the code and the proof can part. Avionics settled
this question decades ago by moving to model-based engineering: the model
is the source, a code generator writes the code, and the generator is
qualified once instead of every program being verified again. SCADE's
qualified generator emits code from statecharts of the same kind as
`statechart!`'s.

This change gives longshore that discipline, in Lean and safe Rust: **the
entire core of an algorithm or protocol is generated from a Lean model
whose theorems are proved, as a safe Rust implementation that is correct
by construction through its equivalence to the Lean model, and explored to
be safe within explicit bounds.** Outside regulated industries, for cloud
providers and the systems they run on, we know of nothing comparable in
common use.

The pieces exist: `longshore_statechart` (a statechart declared once, its
dispatch, graph, drawing and coverage), stateright and longshore's
explorer, and the spike `bench/spikes/lean-refinement/`, which proved a
small machine's theorems in Lean, generated its declaration, and replayed
136,124 explored Rust steps against the compiled Lean model with no
mismatch, catching a deliberate bug at its first step. Google's Anneal,
which links Lean to compiled Rust, was evaluated and rejected the same day
(x86-64 Linux only, no closures, function pointers or statics).

## What Changes
- **`Core`, a language embedded in Lean** for writing an algorithm's or a
  protocol's core: bounded integer domains, booleans, records, fixed
  arrays, enumerations with payloads, tokens, and a bounded outbox;
  expressions and statements with Rust's meaning; functions without
  recursion; loops only over bounded domains. Its semantics, `Core.eval`,
  is a total Lean function, and the theorems of a core are proved about it.
- **Charts in `Core`**: a statechart's structure as Lean data with every
  construct of the notation, its guards and actions `Core` functions, its
  hierarchical semantics in Lean, and its dispatch flattened in Lean into a
  table of leaf and signal, proved equal to the hierarchical semantics.
- **Obligations discharged before generation**: every way a generated step
  could fail (an overflow, an index out of bounds, a division by zero, an
  outbox overrun, a value outside its domain) is a proof obligation, and
  nothing is generated until each is proved.
- **The whole core generated as safe Rust**: domains as newtypes, records,
  enumerations, functions and the flat dispatch, in a module that forbids
  `unsafe`, allocates nothing and has no path to a panic; deterministic
  output, each item naming the Lean definition and the reference section it
  came from; committed, held fresh in CI, and built without Lean.
- **Explicit bounds and a generated exploration**: the bounds a core is
  explored within are declared in Lean beside the model; a stateright model
  of the generated core over them is generated too, with the core's
  invariants, written in `Core`, as properties.
- **Back-to-back testing**: every explored step of the generated Rust is
  replayed by the compiled Lean semantics and must agree on state, outputs
  and outcome, exhaustive by count, every outcome of the chart taken. The
  trace's codec is generated, so no hand-written abstraction stands between
  the two.
- **A receipt for every core**: the theorems and their axioms, the
  obligations, the generator's version, the bounds explored, the steps
  replayed, the outcomes covered, the compiler.
- **Qualification-ready by construction**: a small, deterministic
  generator whose target language's semantics is `Core.eval`, traceability
  from reference to generated line, and back-to-back evidence for every
  core; the generator's printer proved against a Lean semantics of its Rust
  subset is the stated next milestone.
- **Hand-written machines keep working**: `statechart!` stays for machines
  declared in Rust, its dispatch held to the Lean semantics by random walks,
  and such machines may be replayed against a Lean model through an
  application's abstraction.
- **Counting at scale**: coverage counters sharded per thread; none in
  explored builds.
- **Not in this change**: a core of longshore itself (`add-vsr` and its
  replica are to be rewritten on this change separately); proofs of
  liveness; the printer's proof; parsing bytes into typed messages, which
  stays at the hand-written, fuzzed edge of a core.

## Impact
- Affected specs: `statecharts` (ADDED: a core written in Lean; domains,
  tokens and records; obligations discharged before generation; a whole
  core generated as safe Rust; explicit bounds and a generated
  exploration; a receipt for every core; generated cores as fast as
  hand-written ones; the dispatch of hand-written machines held to the
  Lean semantics. MODIFIED: coverage outside the machine's state);
  `model-checking` (ADDED: back-to-back testing of generated cores.
  MODIFIED: diagnostics omitted from explored builds).
- Affected code: `crates/longshore_statechart` (counters, a history
  accessor, a trace writer, the runtime types generated cores use), the new
  Lake package `crates/longshore_statechart/lean/`, `docs/`, CI (a pinned
  Lean toolchain, `scripts/test-lean.sh`), `scripts/test-explore.sh`.
- Builds on: the archived `add-statechart` (the notation's contract S0 to
  S6) and `bench/spikes/lean-refinement/` (the evidence).
