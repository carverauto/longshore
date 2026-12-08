# Change: Statecharts declared in Rust, longshore_statechart

## Why
longshore's protocols are state machines, and its checks need to know
which parts of them a run reached. Today each exploration lists its
coverage cases by hand, at most sixteen (`Seen::reached`), and nothing
ties them to the code: a branch nobody listed is never known to be missed.
`longshore_vsr`'s replica (`add-vsr`) is the largest machine yet, and
`vsr-checking.md` makes its statechart the coverage map that keeps small
bounded models honest.

The Linear Statechart Notation (Samek, 2026) gives a drawing computed from
a model with no geometry, reviewed as a diff. Its workflow keeps the model
in an XML file and generates code from it, which puts a second toolchain
beside Rust and lets model and code drift. `vsr-checking.md` (*The
statechart in Rust*) turns it around: the statechart is a Rust declaration,
checked by `rustc`, expanding to the dispatch, and the drawing, the model
file and the coverage map are derived from it.

## What Changes
- New crate `longshore_statechart`, with no dependency, `publish = false`
  and not in the `longshore` facade, until a published crate needs it:
  - **`statechart!`**, a `macro_rules!` declaration that keeps the
    notation's rules: one fact per line, names never positions, flat states
    each naming its parent, rows in the drawing's order. It declares
    states, entry and exit actions, initial transitions, shallow and deep
    history, transitions with one or more triggers, internal transitions,
    an event left to the parent, and nested choices that end in `else`. Guards and actions are methods
    of a context type, and a method's name is its brief.
  - **What it expands to**: a machine value holding the current state and
    the history it needs, a dispatch that runs one event to completion
    with static `match`es, an identity for each transition and branch, and
    a constant description of the graph.
  - **Checked at compile time**: an unknown state, signal, guard or
    action as a `rustc` error at the name; a choice without a final
    `else` by the grammar; and what needs the whole graph (a signal named
    twice in a state, states out of the outline's order, an initial
    target that is not below its state, a state that cannot be reached)
    as `const` assertions naming the state.
  - **Coverage**: every state entered, every transition and branch taken,
    and every signal no state handled, counted in a table beside the
    machine and outside its state, under the crate's `cover` feature,
    which users turn on for their tests only, and read by coverage runs.
  - **The drawing as text**: the notation's layout (the paper's section
    2.11) ported to Rust, with folding, levels, and a run's counts on each
    row; snapshot files tests rewrite on request, so a change to a machine
    is reviewed as a diff of its drawing.
  - **Export**: a QModel file for the notation's reference
    implementation, for its interactive view.
- **Proven on** the paper's examples, the toaster's lane count the paper's,
  and on `longshore_wal`'s log machine, whose coverage run, its
  campaigns as models, reports coverage from its graph; its explorations
  keep their cases listed by hand.
- `add-vsr` and the design notes name the crate where they named a module
  of `longshore_common`.
- **Not in this change:** orthogonal regions, which the notation does not
  cover; deferred events; moving machines other than the log's;
  `longshore_vsr`'s replica (`add-vsr`).

## Impact
- Affected specs: `statecharts` (ADDED); `model-checking` (ADDED: coverage
  from a statechart).
- Affected code: new `crates/longshore_statechart`; the workspace
  `Cargo.toml`; `crates/longshore_wal` (its log machine declared, its
  coverage run); `crates/longshore-bench`;
  `docs/statechart.md`; `openspec/project.md` (the crate list).
- Depends on `add-wal` for the pilot; `add-vsr` depends on this change.
