Each group ends with a review of its own diff; its findings are fixed before
the next group starts. The no-mistakes gate runs once, at the end of the
change. `add-wal` is done first, for the pilot.

## 0. The contract
- [x] 0.1 (S0 the grammar; S2 an expansion `macro_rules!` can make: a transition's identity is its row's index, found by name in a `const` block, in place of an `enum Tran` of made-up names; `GRAPH` built by `const fn` calls; one dispatch loop; S3 with every rule's error code and seven rules more; S5's characters, with a drawing) `design.md`: the grammar in full, the expansion of each element, every rule of S3 with its error, the drawing's characters and spacing
- [x] 0.2 (not ready: four things blocked building, each confirmed by compiling: a signal handled twice is silent from another crate, a doctest's error code is not checked on stable, a `const GRAPH` cannot hold the counters on 1.89, and one table of counts is shared by a binary's explorations; and gaps in S1's semantics, the grammar and the drawing. The contract was corrected; the design's *What the review changed* lists each) Independent review of the contract
- [x] 0.3 (ready to build on; ten points settled in the design's *Settled after the second review*: order within a state, `Tran` as the library's, generic contexts, the property test's machines, the coverage run as a target, `pass`, the action's place, the drawing's remaining bytes, the fixtures' package) The reviewer checks the corrections once more

## 1. Declaration and dispatch
- [x] 1.1 (the library in `graph`, `find`, `check`, `rules`, `tables`, `run`, `cover`; the macro in four files, `statechart!` with `__statechart_rows!`, `__statechart_edges!` and `__statechart_arms!`, since one file would pass the size limit) `crates/longshore_statechart` (Apache headers, workspace lints, no dependency, `publish = false`, not in the facade, features `cover` and `draw`); `openspec/project.md`'s crate list; `Graph`, rows, identities, `Signal`, `Event` and `signals!`; `statechart!` for states, parents, entry, exit, initial, transitions, targets, actions
- [x] 1.2 (tested by the machine of every kind, `tests/charts/every.rs`, and a lamp over a generic context, `tests/charts/lamp.rs`) Internal transitions with an action and without, `pass`, nested choices ending in `else` and after an action, multiple triggers, history shallow and deep
- [x] 1.3 (fourteen tests in `chart_units`, and the coverage run `chart_cover`; the hooks are closures, since a generic context's functions are not inferred as plain function items) Dispatch by S1: lookup through parents, exits, the action and entries by S1's table, initial chains, history remembered on entry, `start`
- [x] 1.4 (the rules in `checked()`, `check.rs` and `rules.rs`, and the choice's `compile_error!`, also for a branch after `[else]`; thirty-seven fixtures in `tests/fixtures/bin`, one a rule and its variants, and `good`, which keeps every rule; `chart_units`' test `fixtures` makes them a package in the target directory, runs `cargo check` once, and holds what the compiler printed for each to its code, its names and, for an error at a name, the name's place. Writing them found: `pass` as a choice's only outcome was not refused, and is; the rule for an initial transition or a history in a state without substates never spoke, another speaking first, and now does; the rule for `pass` named `a choice` and now names the signal; 65,536 rows were refused as a miscount and are now refused by their number. The 65,536 rows are a graph built in the fixture and not a declaration, which would take the compiler minutes) The checks of S3 in `checked()` and in the calls; a fixture crate for each row and the test that compiles them and reads the compiler's output; the limits
- [ ] 1.5 Review of group 1

## 2. Coverage and drawing
- [ ] 2.1 `static COVER`: states entered, initial and history rows, transitions, branches and ignored signals by leaf, `mark` compiled only with `cover`, `COVER_ON`, read and reset; a coverage run's helper that runs models one after another, resets between them, writes the cover files and fails on a named row not taken
- [ ] 2.2 The drawing by S5: rows, depth and guides, lanes shortest first with ties by first row, glyphs; folded states, levels, briefs, counts and unhandled pairs; the contract's example as its first snapshot
- [ ] 2.3 `check_drawing` with `LONGSHORE_REDRAW`; `to_qmodel`
- [ ] 2.4 Review of group 2

## 3. Checks
- [ ] 3.1 The paper's toaster, PELICAN and `qhsmtst` as test machines, transcribed from the reference implementation's `models/` (MIT, credited in the test files): drawings reviewed against the paper's figures and kept as snapshots; five lanes for the toaster, and the lanes of the other two recorded against the paper's
- [ ] 3.2 A machine of every kind of transition: exit and entry order for every source and target; property tests (Hegel) against an interpreter of `GRAPH`
- [ ] 3.3 The QModel export of the toaster opened in the reference implementation, its rows compared with the text drawing (by hand, once; recorded in `docs/statechart.md`)
- [ ] 3.4 Review of group 3

## 4. The pilot and the bench
- [ ] 4.1 `longshore_wal`'s log machine declared with `statechart!`; its coverage run reporting from `GRAPH`, `model/log.txt` committed and `model/log.cover.txt` written as build output, its hand-listed cases retired
- [ ] 4.2 `longshore-bench`: dispatch through `statechart!` against the same machine written by hand in the same shape, five runs each, a `match` flattened by leaf reported beside them; `COVER_ON` asserted off; the code without `cover` compared with the code without marks; compile time and the macro's recursion at the pilot's size and at a generated declaration the size of `add-vsr`'s replica
- [ ] 4.3 `docs/statechart.md`: the grammar, the semantics, the checks, the drawing and how to review it, coverage, the export, what is not supported
- [ ] 4.4 Review of group 4
