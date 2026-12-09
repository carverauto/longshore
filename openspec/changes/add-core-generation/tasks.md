Each group ends with a review of its own diff, its findings fixed before
the next group starts. The no-mistakes gate runs once, at the end. Every
check that needs Lean runs in `scripts/test-lean.sh`; nothing in a plain
`cargo test` does. The first core is the spike's machine
(`bench/spikes/lean-refinement/`), moved onto the library and generated
whole; a core of longshore follows on a change of its own.

## 1. Counting at scale
- [ ] 1.1 Counters in shards, one a thread up to a fixed number, each on cache lines of its own, summed by `read`, cleared by `reset`; the counting tests unchanged, and a test of eight threads counting one machine type whose sum is exact
- [ ] 1.2 No counting under `--cfg longshore_explore`; `longshore_wal`'s explorations shown to count nothing and to cover the same states
- [ ] 1.3 The cost measured again (one thread, eight threads, counting off) and recorded in `bench/results/statechart-dispatch.md`
- [ ] 1.4 Review of group 1

## 2. `Core`, the language
- [ ] 2.1 `crates/longshore_statechart/lean/`, the Lake package `LongshoreStatechart`: pinned toolchain, Lean's core only, license headers, left out of the crate's Cargo package
- [ ] 2.2 Domains (bounds required, the representation chosen from them, the predicate language with its `eval`), tokens with their owners, records with their relations
- [ ] 2.3 The types, expressions and statements of G1, each operator with Rust's meaning; `Core.check`, decidable; `Core.eval`, total
- [ ] 2.4 Readable syntax by Lean macros; the denotation tactic proving a definition equal to a plain Lean function
- [ ] 2.5 Review of group 2

## 3. Charts, and their dispatch flattened
- [ ] 3.1 Charts in `Core` with every construct of the notation (S0); `WellFormed`, the rules (S3), decidable
- [ ] 3.2 The notation's semantics (S1) as a function; labels, and the theorem that they identify outcomes
- [ ] 3.3 `flatten`, and the theorem that the flat table is the hierarchical semantics for every well-formed chart
- [ ] 3.4 Review of group 3

## 4. Obligations, and the generator
- [ ] 4.1 The obligations of G3 as Lean propositions over a core; their discharge by `omega` and `decide` from the domains, with the core refused, naming the obligation and the function, when one is unproved
- [ ] 4.2 The printer: each construct of `Core` to Rust, syntax-directed, each with its own tests; domains, tokens, records, enumerations, functions, the state with the flat dispatch, `GRAPH` and coverage marks
- [ ] 4.3 The module: `#![forbid(unsafe_code)]`, no allocation, no panicking construct, clippy clean, deterministic bytes, each item naming its `Core` definition and reference section; the traceability table beside it
- [ ] 4.4 The printers' checks: every generated constructor and function against its Lean meaning, exhaustively up to 16 bits, edges and 10,000 seeded values above
- [ ] 4.5 `scripts/test-lean.sh`: `lake build`, every generated module held to the emitter, the printers' checks; in CI on every pull request, its time recorded
- [ ] 4.6 Review of group 4

## 5. Bounds, exploration, back-to-back testing and the receipt
- [ ] 5.1 Bounds declared in Lean beside a core; the stateright model of the generated core over them, the core's invariants as `always` properties, its scenarios as `sometimes`
- [ ] 5.2 The generated trace codec; the Lean replay of every line on label, state and outputs; exhaustive by count; every outcome taken; states generated at the domains' edges
- [ ] 5.3 The receipt of G9, written by the emitter and the replay
- [ ] 5.4 A deliberate printer error caught by the back-to-back run (`%` printed as `/` for one construct)
- [ ] 5.5 Review of group 5

## 6. The first core
- [ ] 6.1 The spike's machine written in `Core` with its reference (`add-vsr`'s V4 and V6), its theorems proved again about `Core.eval`, its obligations discharged, generated whole, explored and replayed, its receipt written
- [ ] 6.2 Its generated step benchmarked against the spike's hand-written one, five runs, recorded in `bench/results/`
- [ ] 6.3 Review of group 6

## 7. Machines declared in Rust
- [ ] 7.1 `Machine::memory`, the history memory read-only
- [ ] 7.2 The test machines that together use every construct, written in `Core` and emitted for the macro; the walks with a recording context; the Lean replay; a deliberate change of the macro's order caught
- [ ] 7.3 `Trace` and the replay through an application's abstraction, for machines declared in Rust; their receipts saying the code is hand-written
- [ ] 7.4 Review of group 7

## 8. Documentation
- [ ] 8.1 `docs/statechart.md` and a page of its own on generated cores: the method from reference to receipt; `Core`; domains, tokens and records, with the guide to choosing a domain; obligations; generation; bounds and back-to-back testing; what is proved, by construction, explored and trusted; where the idea comes from; qualification readiness and the next milestone; how to run each part
- [ ] 8.2 Review of group 8
