# longshore_statechart

Hierarchical state machines declared once, in Rust. `statechart!` takes a
declaration in which each line states one fact (a state and its parent,
an entry or exit action, an initial transition, history, a transition, a
choice) and gives the machine's dispatch as static `match`es, a constant
graph of its rows, counters of what a run took, and its drawing as text
in the Linear Statechart Notation (M. Samek, 2026).

[`docs/statechart.md`](../../docs/statechart.md) describes the
declaration, what a machine does with an event, what the compiler
refuses, how to read and review the drawing, coverage, the QModel export,
and what is not supported.

The crate is built and tested, and `longshore_wal` declares a log's life
with it. It is not published, and not part of the `longshore` facade,
until a published crate needs it. It was built by the OpenSpec change
`add-statechart` (`openspec/changes/archive/2026-12-08-add-statechart/`), whose `design.md`
holds its contract.
