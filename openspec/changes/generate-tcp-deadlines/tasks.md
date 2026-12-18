## 0. Before work
- [ ] 0.1 `rust-version` 1.90 in the workspace, CI and the docs
- [ ] 0.2 UltraState's `generate-for-another-repository` on its `main`

## 1. Specification and proof
- [ ] 1.1 The TCP configuration's limit on connections plus listeners
  (D2); a limit of at most 65,536 if there is none
- [ ] 1.2 `verify/tcp_deadlines/`: the specification with `Open`,
  `Set`, `Clear`, `Earliest` and `NextDue`, its invariants,
  `Model.cfg` and `Production.cfg` (D1, D2, D3)
- [ ] 1.3 tla-rs checks `Model.cfg`
- [ ] 1.4 The TLAPS proof of the invariants; the proof gate passes

## 2. Generation
- [ ] 2.1 Generate `longshore_tcp_deadlines` from `Production.cfg` with
  `--unsigned`, `--in_place` and `--manifest=standalone`, and its check
  crate from `Model.cfg`
- [ ] 2.2 `same-but-constants` passes; the check crate's modes pass;
  the receipt is written and listed
- [ ] 2.3 The package check refuses the check crate in a published
  manifest

## 3. Comparison
- [ ] 3.1 The harness that runs both tables side by side (D5)
- [ ] 3.2 Exhaustive comparison within bounds
- [ ] 3.3 Random comparison at production sizes
- [ ] 3.4 The unit tests and TCP explorations against the generated
  table
- [ ] 3.5 `comparison.md`: every difference and its class
- [ ] 3.6 Benchmark `tcp_deadlines`, both tables (D6)

## 4. Replacement
- [ ] 4.1 `Deadlines` wraps the generated core; same public API
- [ ] 4.2 The battery: workspace tests, TCP explorations with the same
  state counts, a short fuzz run of `tcp_model_steps`, mutants on the
  wrapper, clippy, docs, licence headers, the package check
- [ ] 4.3 The benchmark again, after the replacement
- [ ] 4.4 CI for the component (D7)

## 5. Finish
- [ ] 5.1 The answers for group A: what this change settled, what it
  left open, and what each kind of component needs
- [ ] 5.2 Validate and archive
