Each group ends with a review of its own diff, its findings fixed before
the next group starts. The no-mistakes gate runs once, at the end. Every
check that needs Lean runs in `scripts/test-lean.sh`; nothing in a plain
`cargo test` does. Group 1 comes before `add-vsr`'s group 4; groups 2 to 4
come before `add-vsr`'s task 2.1, whose replica's chart is written in Lean.

## 1. Counting at scale
- [ ] 1.1 Counters in shards, one a thread up to a fixed number, each on cache lines of its own, summed by `read` and cleared by `reset`; the counting tests unchanged, and a test of eight threads counting one machine type whose sum is exact
- [ ] 1.2 No counting under `--cfg longshore_explore`; `longshore_wal`'s explorations checked to count nothing and to cover the same states
- [ ] 1.3 The cost measured again (one thread, eight threads, counting off) and recorded in `bench/results/statechart-dispatch.md`
- [ ] 1.4 Review of group 1

## 2. A chart in Lean, and its semantics
- [ ] 2.1 `crates/longshore_statechart/lean/`, the Lake package `LongshoreStatechart`, on a pinned toolchain, no dependency but Lean's core; license headers; left out of the crate's Cargo package (`exclude`)
- [ ] 2.2 `Chart`: S0 as data over the user's finite types; `WellFormed`, S3's rules as a decidable predicate
- [ ] 2.3 `Semantics`: S1 as a function, `start` and `dispatch` over a world, returning the configuration and context after, the label and the actions run; the theorem that labels identify outcomes in a well-formed chart
- [ ] 2.4 `Machine::memory`, the history memory read-only, in the Rust crate
- [ ] 2.5 Review of group 2

## 3. The declaration generated, and the dispatch held to the semantics
- [ ] 3.1 `Emit`: a chart's `signals!` and `statechart!` declarations, marked generated with their source; refused for a chart that does not keep the rules, naming the rule
- [ ] 3.2 The test machines `every`, `qhsmtst`, the toaster and PELICAN written in Lean and emitted, their drawings and exports unchanged; further machines added until the walks take an outcome of every construct (`pass`, shallow and deep history, nested choices, an action before a choice, entry, exit and initial actions), which the walks' report lists
- [ ] 3.3 The walks: a recording context in Rust, the trace of walks, and the Lean replay with a world answering from the record; every row of every test machine taken; a deliberate change of the Rust dispatch's order caught
- [ ] 3.4 `scripts/test-lean.sh`: `lake build`, the generated declarations held to the emitter, the walks; in CI on every pull request, its time recorded
- [ ] 3.5 Review of group 3

## 4. Refinement of a proved model
- [ ] 4.1 `Trace` in the Rust crate (no dependency): steps written, events offered counted, rows taken reported, `finish` failing unless steps equal offers
- [ ] 4.2 `Replay` in the Lean package: decoders and a model given by the application; every line judged on label, configuration, state and outputs; mismatches and untaken rows reported; non-zero exit on either
- [ ] 4.3 The spike moved onto the crate's machinery as its first user, as an example in the crate: the primary's chart in Lean, its theorems, its exploration replayed, its deliberate bugs, one for each field of its abstract state and outputs, caught
- [ ] 4.4 Review of group 4

## 5. Domains and functions generated from Lean
- [ ] 5.1 `Pred`, the predicate language, with `eval` and its Rust printing; `Domain`, bounds required, the representation chosen from them, refused without both bounds or without a representation
- [ ] 5.2 Domains emitted as newtypes with one checked constructor; tokens minted by their owner's method, carrying the owner's identity, checked where taken, within a fixed outer domain; records with a checked relation
- [ ] 5.3 `Expr`, the expression language, each operator with Rust's meaning (`Int.tdiv`, `Int.tmod` for signed `/` and `%`), intermediates in their operands' representation, widening only by an explicit cast; functions emitted only with the proofs that they land and fit; `Option` results; `From` only with the proof of inclusion, `TryFrom` otherwise
- [ ] 5.4 The printers checked: every generated check and function against its Lean meaning, exhaustively up to 16 bits, edges and 10,000 seeded values above; in `scripts/test-lean.sh`
- [ ] 5.5 The spike's machine moved onto domains: its positions and the backup's index as domains, its median a generated function, proved for every input
- [ ] 5.6 Review of group 5

## 6. Documentation
- [ ] 6.1 `docs/statechart.md`: charts written in Lean; the emitter; the walks; refinement and what a replay establishes (proof by exhaustion within bounds, given the trusted base, and what lies beyond); domains, tokens, records and generated functions, with the guide to choosing a domain; what is proved, checked and trusted; how to run each
- [ ] 6.2 Review of group 6
