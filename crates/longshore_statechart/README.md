# longshore_statechart

Hierarchical state machines declared once, in Rust. `statechart!` takes a
declaration in which each line states one fact (a state and its parent,
an entry or exit action, an initial transition, history, a transition, a
choice) and gives the machine's dispatch as static `match`es, a constant
graph of its rows, counters of what a run took, and its drawing as text
in the Linear Statechart Notation (M. Samek, 2026).

Not published: the crate is being built by the OpenSpec change
`add-statechart` (`openspec/changes/add-statechart/`), whose `design.md`
holds its contract.
