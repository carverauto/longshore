Each group ends with a review of its own diff; its findings are fixed before
the next group starts. The no-mistakes gate runs once, at the end of the
change. `add-wal` is done first, for the pilot.

## 0. The contract
- [ ] 0.1 `design.md`: the grammar in full, the expansion of each element, every rule of S3 with its error, the drawing's characters and spacing
- [ ] 0.2 Independent review of the contract

## 1. Declaration and dispatch
- [ ] 1.1 `crates/longshore_statechart` (Apache headers, workspace lints, no dependency, `publish = false`, not in the facade, features `cover` and `draw`); `openspec/project.md`'s crate list; `Graph`, rows, identities; `statechart!` for states, parents, entry, exit, initial, transitions, targets, actions
- [ ] 1.2 Internal transitions, nested choices ending in `else`, multiple triggers, history shallow and deep
- [ ] 1.3 Dispatch by S1: lookup through parents, exits and entries by the least common ancestor, initial chains, history, `start`
- [ ] 1.4 The checks of S3, a `compile_fail` doctest each naming the error code it expects; malformed declarations with readable errors
- [ ] 1.5 Review of group 1

## 2. Coverage and drawing
- [ ] 2.1 Coverage counters outside the state, transitions, branches and ignored signals by leaf, `mark` compiled only with `cover`, read and reset through `GRAPH`; a harness helper that runs models one after another and resets between them
- [ ] 2.2 The drawing by S5: rows, depth and guides, lanes shortest first, glyphs, gaps; folding, levels, briefs, counts
- [ ] 2.3 `check_drawing` with `LONGSHORE_REDRAW`; `to_source` and `check_source`; `to_qmodel`
- [ ] 2.4 Review of group 2

## 3. Checks
- [ ] 3.1 The paper's toaster, PELICAN and `qhsmtst` as test machines, transcribed from the reference implementation's `models/` (MIT, credited in the test files): drawings reviewed against the paper's figures and kept as snapshots; five lanes each
- [ ] 3.2 A machine of every kind of transition: exit and entry order for every source and target; property tests (Hegel) against an interpreter of `GRAPH`
- [ ] 3.3 The QModel export of the toaster opened in the reference implementation, its rows compared with the text drawing (by hand, once; recorded in `docs/statechart.md`)
- [ ] 3.4 Review of group 3

## 4. The pilot and the bench
- [ ] 4.1 `longshore_wal`'s log machine declared with `statechart!`; its exploration reporting coverage from `GRAPH`, writing `model/log.txt` and `model/log.cover.txt`, its hand-listed cases retired
- [ ] 4.2 `longshore-bench`: dispatch through `statechart!` against a hand-written `match` of the same machine, five runs each; the code without `cover` compared with the code without marks; compile time and the macro's recursion at the pilot's size and at a generated declaration the size of `add-vsr`'s replica
- [ ] 4.3 `docs/statechart.md`: the grammar, the semantics, the checks, the drawing and how to review it, coverage, the export, what is not supported
- [ ] 4.4 Review of group 4
