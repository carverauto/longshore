## Context
This design was evaluated against the elements of thought and the
intellectual standards of Paul and Elder's *Miniature Guide to Critical
Thinking*; *Evaluation* at the end lists the findings and where each is
met.

`openspec/design/vsr-checking.md` (*Coverage from a graph of the state
machine*) sets out the idea and the workflow; this change builds it, in a
crate of its own rather than the module of `longshore_common` the note
first named. The
notation is M. Samek, "State Machine Modeling for the AI Era: The Linear
Statechart Notation", preprint, Nov 25, 2026
(`doi.org/10.5281/zenodo.24519411`, CC BY 4.0; the notation free to use,
its reference implementation MIT).

## Goals / Non-Goals
- Goals: one Rust declaration per machine that is the only source of its
  dispatch, its drawing and its coverage map; every rule of the paper's
  checker enforced at compile time; dispatch as fast as a hand-written
  `match`; coverage at no cost outside checked builds; the drawing
  deterministic, reviewable as text, and faithful to the paper's layout.
- Non-Goals: orthogonal regions; deferred events; an interactive viewer
  (the reference implementation serves, through the export); generating
  Rust from QModel files.

## Alternatives considered
| Option | Why not, or why |
|---|---|
| The paper's workflow: QModel XML as source, code generated | A second toolchain (an XML reader, a generator); actions in CDATA that `rustc`, clippy and the mutants do not see; model and code drift unless regenerated |
| A map: hand-written Rust, a QModel file beside it, marks placed by hand | Drift between them is caught only at run time, and only for marks taken |
| A procedural macro | Better error messages, but a crate of its own; with `syn`, a dependency. The fallback if `macro_rules!` errors prove too poor (*Risks*) |
| An existing crate: `statig` (hierarchical machines by procedural macro), `smlang` (a declarative DSL) | Each brings `syn` and its own model of a machine; none gives its graph as data, so the drawing and coverage would need forking it; a dependency on the data path needs a benchmark first (first principle 7) |
| A module of `longshore_common` (this proposal's first draft) | `longshore_common` is published: an unfinished public macro would ship on crates.io with its next release |
| `const` tables with function pointers, dispatch by lookup | No macro needed for dispatch, but indirect calls the optimizer cannot inline, and errors without lines |
| **`macro_rules!` declaration expanding to `match`es and `const` data** (chosen) | One source, `rustc` errors at the line, static dispatch, no dependency |

## Decisions
- **Where it lives.** A crate of its own, `longshore_statechart`, with no
  dependency, `publish = false` and out of the facade, as every unfinished
  component of longshore is; it is published when the first published
  crate needs it. Its users (`longshore_wal`, `longshore_vsr`) are
  unpublished too. The macro and the machine types are always built; the
  counting is under the feature `cover`, the renderer and the exports
  under `draw`, both turned on by users' development dependencies only.
- **The grammar** follows the format's rules, so a line states one fact:

  ```rust
  statechart! {
      machine Log, context LogCore, event Ev, signal Sig;
      initial -> closed;

      state closed {
          OPEN -> scanning / read_record;
      }
      state open {
          entry / count_open;
          initial -> writing;
          history shallow -> writing;
          FAIL, POISON -> poisoned / fail_waiting;
      }
      state scanning : open {
          ENTRY_READ {
              [chain_holds]   / take_entry;
              [past_window]   -> searching;
              [else]          -> searching / note_hole;
          }
      }
      state writing : open {
          SYNCED / raise_flushed;
      }
      // …
  }
  ```

  `state name : parent { … }` with the parent's name, never nested blocks,
  so moving a state changes one word. Inside a state, in this order:
  `entry`, `exit`, `initial`, `history`, then transitions in the order the
  modeler chooses. A transition is triggers, then an optional target
  (`-> state`, or `-> state history` to enter through its history), then
  an optional action (`/ method`), or a block of branches in evaluation
  order ending in `[else]`, each a branch of the same shape or a nested
  block. A transition without a target is internal. Every block ends in
  `[else]`, even one that does nothing (`[else];`), so that every outcome
  of a choice is a row with an identity, drawn and counted.
- **Guards and actions** are methods of the context:
  `fn guard(&self, ev: &Ev) -> bool` and `fn action(&mut self, ev: &Ev)`.
  A method's name is its brief, drawn with underscores as spaces. `Ev`
  gives its signal through `fn signal(&self) -> Sig`, an enum the user
  owns.

## The contract

### S1 Semantics
- **Run to completion.** `dispatch(&mut machine, &mut context, &ev)` runs
  one event wholly, and returns the identity of the transition or branch
  it took, or none if no state handled the signal. Actions cannot
  dispatch, since the context is borrowed.
- **Inheritance.** A signal is looked up in the current leaf state, then in
  each parent in turn; the first that handles it takes it. Guards are
  evaluated in order, and the final `[else]` takes what no guard did. A
  signal no state handles is ignored, and counted as unhandled in the
  current leaf (S4).
- **Exits and entries.** A transition from source `S`, the state that
  handles it, to target `T` exits states from the current leaf up to, but
  not including, the least common ancestor of `S` and `T`, running exit
  actions from the leaf outward, and enters down to `T`, running entry
  actions; a self-transition exits and enters `S`. Then the initial
  transitions are followed to a leaf, or the history to the leaf it
  remembers. These are the paper's: a transition exits every lit state
  that does not also contain its target.
- **History.** A composite with history remembers its last active direct
  substate (shallow) or leaf (deep) when it is exited; the default
  transition is taken on its first entry through history.
- **Internal transitions** run their action and change no state, running
  no exit or entry action.
- **Start.** `Machine::start(&mut context)` takes the top initial
  transition and its chain.

### S2 What the macro expands to
- `enum State` (every state), `enum Tran` (every transition and every
  branch, named by state, signal and the briefs of its guards), and
  `struct Machine` holding the current leaf and one history slot per
  composite with history: small, `Copy`, `Hash`, `Eq`, so a protocol
  state that holds it stays a value stateright can clone and hash.
- One function per state: a `match` on the signal in model order, falling
  through by a direct call to its parent's function; exit and entry walk a
  constant table of parents. Nothing allocates; nothing is dynamic.
- `const GRAPH: Graph`: the rows in model order (states with their
  parents, entries, exits, initials, histories, transitions and branches,
  each with its triggers, target, guard and action names), from which the
  drawing, the exports and the coverage map are derived.

### S3 Checks at compile time
| Rule (the paper's checker, section 3.5, and this format's) | How |
|---|---|
| Unknown state as target or parent | An unknown variant of `State`, at its line |
| Unknown guard or action | An unknown method, at its line |
| A signal handled twice in one state | A duplicate `match` arm under `deny(unreachable_patterns)`, at its line |
| A cycle among parents | A `const` assertion naming the state |
| An initial transition whose target is not a substate | A `const` assertion naming the state |
| A composite without an initial transition | A `const` assertion naming the state |
| A block of branches without a final `[else]`, or with `[else]` before its end | The grammar, at the block |
| A state never entered by any transition, initial or history | A `const` assertion naming the state |

Each rule has a `compile_fail` doctest naming the error code it expects
(`E0599` for an unknown variant or method, `E0080` for a `const`
assertion, the lint for a duplicate arm), so a check that starts failing
for another reason is caught, without a dependency.

### S4 Coverage
Each transition and branch, and each pair of a leaf state and a signal no
state handled, has a counter in a static table the macro declares beside
the machine, outside its state. Taking one calls `mark`, whose body is
compiled only with `longshore_statechart`'s `cover` feature. A user turns
it on in its development dependencies, so its tests and explorations count
and its library, built for anything else, does not: there the call inlines
to nothing, and the unused table costs a few bytes. Counters are atomic,
since stateright's checker runs on several threads, and are read and reset
through `GRAPH`.

The table is one per machine type in a process, so models whose coverage
is reported run one after another in a process, reset between them; models
that run side by side run in separate processes, as the explorations'
parts already do. Pairs of transitions and tuples of states are computed by
the harness from the identities `dispatch` returns, not stored by the
machine.

### S5 The drawing
`GRAPH.draw(&View)` returns the drawing as text, by the paper's section
2.11, with no search:
1. the rows in model order, skipping the contents of folded states and
   choices;
2. each row's depth, drawn as indentation with nesting guides;
3. the labels measured, the lanes to the right of the widest;
4. each transition's target row: its target's rail, or that of the
   outermost folded state hiding it; transitions whose source is hidden
   dropped;
5. transitions grouped into nets by target (into history a net of its
   own), and nets assigned to lanes shortest range first, each into the
   innermost lane free over its whole range;
6. rows, rails, lanes, junction dots, arrowheads, history markers, internal
   stubs and choice spines drawn in box-drawing characters, a lane crossing
   a rail drawn as a gap in the rail.

`View` sets folded states, a level, whether briefs of actions are shown,
and optionally a coverage table, which adds each row's count and marks the
rows never taken. The text is deterministic: the same graph and view give
the same bytes on every host.

### S6 Snapshots, the canonical text and the export
- `longshore_statechart::check_drawing(&GRAPH, path)` compares the drawing with a
  file and fails on a difference; with `LONGSHORE_REDRAW=1` it rewrites the
  file instead. Each machine keeps `model/<machine>.txt`, and a run of its
  checks writes `model/<machine>.cover.txt`.
- `GRAPH.to_source()` gives the declaration's canonical text: the order of
  rows, one fact a line, aligned columns. `longshore_statechart::check_source(file)`
  fails if the declaration in a source file is not canonical, and rewrites
  it under `LONGSHORE_REDRAW=1`. rustfmt leaves macro bodies alone, so this
  is the formatter.
- `GRAPH.to_qmodel()` gives a canonical QModel file, `qmodel-1`, with
  guards and actions as their briefs in comments and no code. The schema
  allows only QP's frameworks, so the file names `qpc`, which is not true
  of the machine, and says so in a `doc` element: the file is for drawing
  in the reference implementation, never for validation against QP or for
  generating code.

## The checks of this change
- **The paper's examples** declared as test machines (toaster, PELICAN,
  `qhsmtst`): their drawings match snapshots made once and reviewed against
  the paper's figures, and their lane counts are those the paper states,
  five for the toaster's nine transitions and six nets, five for PELICAN,
  five for `qhsmtst`'s 21 transitions.
- **Semantics**: a test machine of every kind of transition, the order of
  exit and entry actions checked against the rules of S1 for every pair of
  source and target; property tests (Hegel) of random graphs dispatching
  random signals against an interpreter of `GRAPH`.
- **Compile-time checks**: a `compile_fail` doctest for each row of S3;
  malformed declarations to keep the grammar's errors readable.
- **Coverage**: marks counted with `cover`; without it, the dispatch's
  code is the same as without marks (checked by the bench); unhandled
  signals counted by leaf.
- **The pilot**: `longshore_wal`'s log machine declared with `statechart!`,
  its exploration reporting coverage from `GRAPH` and writing its observed
  drawing, the explorer's hand-listed cases for it retired.
- **Speed**: dispatch through `statechart!` against a hand-written `match`
  of the same machine, in `longshore-bench`: the medians of five runs
  within each other's ranges. And the cost of compiling: the time to build
  the pilot's declaration and a declaration the size of `add-vsr`'s
  replica, generated for the bench.

## Risks / Trade-offs
- `macro_rules!` gives terse errors for a slip in its grammar ("no rules
  expected"). Mitigated by a small grammar and tests of malformed input;
  the fallback is a procedural macro on `std`'s `proc_macro` alone, without
  `syn`, in a small crate of its own.
- Deep recursion in the macro for large machines can hit the recursion
  limit, and a token-munching macro's compile time grows faster than the
  declaration; the bench measures both at the size of `add-vsr`'s replica,
  and the procedural macro is the fallback if either is too much.
- A crate more in the workspace, justified by not shipping an unfinished
  macro in a published crate.
- The notation has no regions, so orthogonal concerns nest as products
  (`primary_fast`, `primary_guarded`).
- The QModel export cannot validate against the published schema until it
  accepts a Rust framework.

## Questions settled
The question this design left open, answered. None is open.

1. **Should the other machines longshore explores (`Net`'s connections,
   `Files`, the cache) move to `statechart!`? Not in this change, and not
   all at once: one machine a change, in an order two rules give.**
   - **A published crate cannot depend on an unpublished one.**
     `longshore_tcp` and `longshore_file` are published, so `Net` and
     `Files` can move only after `longshore_statechart` is, which waits
     for the first published crate that needs it. The cache is
     unpublished, so its machines can move first.
   - **A machine moves when the move pays.** The pilot (the log's
     machine) and `longshore_vsr`'s replica must first show that the
     declaration reads well, costs nothing at run time (the bench) and
     compiles in reasonable time. After that a machine moves when its
     coverage has a known gap, or when it is being changed anyway: moving
     working code only to move it buys a risk and nothing else.

   Each move is its own change, and keeps the machine's explorations as
   they are: they must pass before and after with the same bounds, and
   only then are its cases listed by hand retired for coverage from its
   graph. Nothing in this change moves another machine; the order is
   recorded for the changes that follow.

## Evaluation against the Miniature Guide to Critical Thinking

| Element or standard | Finding on the first draft | Where it is met |
|---|---|---|
| Implications, significance | The module was to live in `longshore_common`, which is published: an unfinished public macro would ship on crates.io | A crate of its own, `publish = false` (*Decisions*, *Alternatives considered*) |
| Breadth, fairness | Existing Rust crates for hierarchical machines were not weighed | *Alternatives considered*: `statig`, `smlang` |
| Logic, completeness | A choice without `else` and no guard true did nothing, with no identity, so that outcome was neither drawn nor counted | Every choice ends in `[else]` (grammar, S3) |
| Completeness | A signal no state handled went uncounted, so a protocol's ignored messages were invisible to coverage | Counted by leaf (S1, S4) |
| Accuracy | "Every build that runs tests turns `sim` on" was not true of every crate, and a published feature would gate a debugging aid | The crate's own `cover` feature, turned on by users' development dependencies (S4) |
| Logic | One counter table per machine type is shared by tests that run side by side in one process, mixing their counts | Reported models run one after another, or in separate processes (S4) |
| Accuracy | A `compile_fail` doctest passes for any error, so a check failing for the wrong reason would go unnoticed | Each names the error code it expects (S3) |
| Precision | "Within noise" was not defined | Medians of five runs, each within the other's range |
| Assumptions | A token-munching macro's compile time at the replica's size was assumed acceptable | Measured at that size; the procedural macro is the fallback (*Risks*) |
| Accuracy | The export's `framework="qpc"` was presented as a formality | Stated as untrue of the machine, and the file's use limited to drawing (S6) |

