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
  so a state's block is flat however deep the state lies. Inside a state, in this order:
  `entry`, `exit`, `initial`, `history`, then transitions in the order the
  modeler chooses. A transition is triggers, then an optional target
  (`-> state`, or `-> state history` to enter through its history), then
  an optional action (`/ method`), or a block of branches in evaluation
  order ending in `[else]`, each a branch of the same shape or a nested
  block. A transition without a target is internal. Every block ends in
  `[else]`, even one that does nothing (`[else];`) or leaves the event
  to the parent (`[else] pass;`), so that every outcome of a choice is a
  row with an identity, drawn and counted. S0 has the grammar in full.
- **Guards and actions** are methods of the context:
  `fn guard(&self, ev: &Ev) -> bool` and `fn action(&mut self, ev: &Ev)`;
  entry, exit and initial actions take no event (S0). A method's name is
  its brief, drawn with underscores as spaces. `Ev` gives its signal
  through `fn signal(&self) -> Sig`, an enum the user owns.

## The contract

Completed in task 0.1 and corrected after its review (task 0.2), which
compiled a spike of the expansion and each claim it doubted; *What the
review changed* lists its findings.

### S0 The grammar
```
chart    = "machine" Ident "," "context" Type "," "event" Type "," "signal" Type ";"
           "initial" "->" Ident [ "/" Ident ] ";"
           { state }
state    = "state" Ident [ ":" Ident ] "{" { item } "}"
item     = "entry" "/" Ident ";"
         | "exit" "/" Ident ";"
         | "initial" "->" Ident [ "/" Ident ] ";"
         | "history" ( "shallow" | "deep" ) "->" Ident ";"
         | Ident { "," Ident } outcome
outcome  = "->" Ident [ "history" ] [ "/" Ident ] ";"     a transition
         | "/" Ident ";"                                   internal, with an action
         | ";"                                             internal, doing nothing
         | "pass" ";"                                      left to the parent
         | [ "/" Ident ] "{" { "[" Ident "]" outcome } "[" "else" "]" outcome "}"
```
- The words `entry`, `exit`, `initial`, `history`, `shallow`, `deep`,
  `else` and `pass` are the notation's; a signal, guard, action or state
  of one of those names is refused (S3).
- **Model order is declaration order.** A state is declared after its
  parent, and a state's substates follow it before any state that is not
  below it, so the declaration reads as the outline the drawing shows,
  and a row's index (S2) is its place in the text. A declaration out of
  that order is refused (S3). Within a state, items stand in their
  order: `entry`, `exit`, `initial`, `history`, then its transitions as
  the modeler orders them; a state has at most one of each of the first
  four.
- A chart is declared in a module of its own: it gives that module the
  machine's type under the name the header gives, and `State`, `Tran`,
  `GRAPH` and `COVER`, all public and documented.
- The context is a concrete type. A generic owner gives its machine a
  concrete view of what its guards and actions touch; many machines of
  one owner (a set's logs) each get a view of their own.
- Signals are a type that implements `Signal`; the event implements
  `Event`:

  ```rust
  pub trait Signal: Copy {
      const COUNT: usize;
      fn index(self) -> usize;                 // below COUNT
      fn name(index: usize) -> &'static str;
  }
  pub trait Event { type Signal: Signal; fn signal(&self) -> Self::Signal; }
  ```
  `signals! { pub enum Sig { OPEN, FAIL } }` declares an enum and its
  `Signal`, with the lint attributes names in capitals need, and with
  `Clone`, `Copy`, `PartialEq`, `Eq`, `Hash` and `Debug` derived, which
  a user must not derive again.
- Guards are `fn(&self, &Ev) -> bool` and are called through a shared
  borrow, so a guard cannot change the context. Actions of transitions
  and branches are `fn(&mut self, &Ev)` and return nothing; entry, exit
  and initial actions are `fn(&mut self)`, since no event is in hand
  when a machine starts.

### S1 Semantics
- **Start.** `Machine::start(&mut context) -> Machine` is the only way to
  make a machine: it runs the top initial transition's action, enters
  its target from the outermost state down, and follows initial
  transitions to a leaf. There is no machine before it.
- **Run to completion.** `machine.dispatch(&mut context, &ev)` runs one
  event wholly, and returns the identity (`Tran`, S2) of the outcome
  that ended it, or none if no state handled the signal. Actions cannot
  dispatch, since the context is borrowed.
- **Lookup.** A signal is looked up in the current leaf, then in each
  parent in turn; the first state that names it handles it, whatever its
  guards: guards are evaluated in order and the final `[else]` takes
  what none did, so a state that names a signal hides its parents'
  handlers for it. The one way back is `pass`: an outcome that leaves
  the event to the parent, as if this state had not named the signal;
  from a top state it leaves the event unhandled. A signal no state
  handles is ignored, and counted for the current leaf (S4).
- **A transition** from source `S`, the state that handles the signal,
  to target `T`, with the machine in a leaf at or below `S`:

  | `T` is | Exited, innermost first | Entered, outermost first |
  |---|---|---|
  | `S` itself | the leaf up to and including `S` | `S` |
  | below `S` | the leaf up to, not including, `S` | from below `S` down to `T` |
  | above `S` | the leaf up to, not including, `T` | nothing |
  | elsewhere | the leaf up to, not including, the least common ancestor of `S` and `T` | from below that ancestor down to `T` |

  So a state is exited only if it does not contain the target, but for
  a transition to itself. **The order is: exit actions, then the
  transition's action, then entry actions**, UML's order; QP runs the
  action first. Then, from `T`: if the transition is `-> T history`,
  `T`'s history; otherwise `T`'s initial transition; either is followed
  until a leaf is reached.
- **An initial transition** of a state runs when the state is the place
  a transition, or another initial transition, came to rest: its action
  runs after the state's entry action, then the states from below it
  down to its target are entered. Its target is any state below it.
- **History.** A state that declares history remembers, each time one of
  its substates is entered, which: the direct substate (shallow) or the
  leaf (deep). While it has entered none it remembers none.
  `-> T history` exits and enters by the table above as any transition
  to `T` does, and then, with `T` active: with nothing
  remembered, the history's default as an initial transition; shallow,
  the remembered substate and from there its initial transitions; deep,
  the states down to the remembered leaf, running their entry actions
  and no initial action. A state without history has no memory, and the
  memory of an active state says only what the current leaf says, so it
  adds no states to a search.
- **Internal transitions** (`/ action;` and `;`) change no state and run
  no exit or entry action.
- **An action before a choice** (`/ action { … }`) runs when that point
  is reached, before the guards of the block are evaluated.

### S2 What the macro expands to
`macro_rules!` cannot make a name from two, count, or look ahead, so the
expansion needs none of the three:

- `enum State`, its variants the states' own names. `struct Tran(u16)`,
  an outcome's **identity: the index of its row in `GRAPH`**.
  `GRAPH.find("scanning", "ENTRY_READ", &["past_window"])` gives the row
  of a state's signal through the guards on the way, `"else"` among
  them; it is a `const fn`, and what a test uses to name a transition.
  `GRAPH.label(tran)` shows it: `scanning.ENTRY_READ[past_window]`.
- `const GRAPH: Graph<ROWS>`, built by a `const` block of one builder
  call a row, in declaration order, each a `const fn` that takes the
  graph and returns it; names are the declaration's own tokens, by
  `stringify!`. A second `const` block of the same shape counts the rows
  first. The builder ends with `checked()`, which runs the checks of S3
  that need the whole graph. The drawing, the exports and coverage are
  read through `GRAPH.rows()`, which is not generic.
- `struct` named by the header: the current leaf and a byte for each
  state, the substate it remembers if it declares history; `Copy`,
  `Hash`, `Eq`,
  with `leaf()` to read it, so a protocol state that holds it stays a
  value stateright can clone and hash. A context that keeps its machine
  in a field copies it out, dispatches, and puts it back.
- `dispatch`: one loop over `match state { State::scanning => match
  signal { <Sig>::ENTRY_READ => …, _ => { state = State::open;
  continue } }, … }`: a signal a state does not name goes to its parent
  by a constant assignment, as `pass` does, and a top state's `_` arm
  returns `None`. Guards are called as `<Cx>::guard(&*cx, ev)` and
  actions as `let () = cx.action(ev);`, so a guard that takes
  `&mut self`, and a guard written where an action belongs, do not
  compile. A transition's arm calls the library's `transit`, which
  walks the tables made of `GRAPH` for the exits and entries of S1; entry, exit and initial
  actions are called through generated `match`es on the state. Nothing
  allocates, nothing is a function pointer.
- **A row's index at its arm**: `const { GRAPH.find(…) }`, searched when
  the crate is compiled; a branch nested in another passes its path down
  the recursion.
- `static COVER`: the counters (S4), beside the machine and outside it.
- Every item carries a doc comment. The expansion is checked under the
  workspace's lints from a crate that uses it, which is how it is always
  used: the crate's own tests are integration tests.

**Limits**: 255 states, 65,535 rows, a state 15 levels below a top
state and a branch 15 choices deep, each refused with its own message;
and some 120 items in one state, which is the compiler's recursion
limit, reported by the compiler, and which the declaring crate may
raise. The module of a chart also holds the private `TABLES` and `ALL`,
and re-exports `Tran`, so a `use` of `longshore_statechart::Tran`
beside a chart names it twice. The compiler's own bound on `const`
evaluation was met at some 1,800 rows in the review's measurements, far
above the replica's size; the bench records the time to compile (task
4.2).

What a spike of this expansion showed, and the review's experiments
with it: states, parents, several triggers, internal transitions,
nested choices, the counted `GRAPH`, the row found in a `const` block
and the dispatch loop compile on the workspace's toolchain, and from
another crate under the workspace's lints; `const` panics with messages
made from names work on 1.89; 40 states and 281 rows compile in 1.2 s.
Entry and exit dispatch, `go`, history, `start`, `pass` and the counters
are not in the spike, and are what task group 1 builds first.

### S3 Checks at compile time
| Rule | How | Reported as |
|---|---|---|
| Unknown state as target or parent | An unknown variant of `State` | `E0599`, at the name; for a parent also `E0080`, "state `a` has a parent that is no state: `x`" |
| Unknown guard or action | A method call | `E0599`, at the name |
| A guard or action with the wrong arguments or result; a guard taking `&mut self`; a guard where an action belongs or the reverse | The calls of S2 | `E0061` or `E0308` |
| Unknown signal | An unknown variant of the signal type | `E0599`, at the name |
| A choice that does not end in `[else]`, or with a branch after it | The grammar's rules for it | `compile_error!`: "a choice ends in `[else]`: state `a`, signal `A`" |
| A fragment that is no item | No rule takes it | The compiler's "no rules expected", at the token |
| A state declared twice | Two variants of one name | `E0428` |
| A signal named twice in one state, in one row or in two | `checked()` | `E0080`: state `open` handles `POISON` twice |
| Two guards of one name in a choice | `checked()` | `E0080`, naming the state and the guard |
| Two `entry`, `exit`, `initial` or `history` items in a state | `checked()` | `E0080`, naming the state |
| A state's items out of their order: entry, exit, initial, history, then its transitions | `checked()` | `E0080`, naming the state |
| A state declared before its parent, or after a state that is not below its parent | `checked()` | `E0080`, naming the state |
| An initial transition whose target is not below its state; a shallow history's default that is not a direct substate, or a deep one's that is not below | `checked()` | `E0080`, naming the state |
| A state with substates and no initial transition | `checked()` | `E0080`, naming the state |
| `initial` or `history` in a state without substates | `checked()` | `E0080`, naming the state |
| `-> state history` to a state that declares none | `checked()` | `E0080`, naming both |
| A state not reachable from the top initial transition: by the targets of the transitions of reachable states, the initial transition of a state a transition comes to rest at, the history default of a state entered through its history (or, shallow, the initial transition of a reachable substate it remembers), and the states above them; a state entered only on the way to a target runs neither its initial transition nor its history | `checked()` | `E0080`, naming the state |
| `pass` with an action anywhere on the path from its trigger, or as every outcome of a signal (`SIG pass;`, `SIG { [else] pass; }`) | `checked()` | `E0080`, naming the state and the signal |
| A name that is one of the notation's words | `checked()` | `E0080`, naming it |
| More than 255 states or 65,535 rows; a state more than 15 levels below a top state | `checked()` | `E0080`, naming the state that lies too deep |

`checked()` panics in a `const` context with a message made there from
the names; the compiler prints it with `E0080`, at the declaration as a
whole. A cycle among parents cannot be written: a parent comes first.

**How the checks are tested.** A doctest's `compile_fail,E0599` does not
check the code on a stable toolchain, and a `compile_error!` or a lint
has no code. So each rule has a fixture, a source file that declares one
wrong chart (`tests/fixtures/bin`), beside one that keeps every rule.
One test makes them a package in the target directory, each a binary
with the crate as its one dependency, runs `cargo check` on it once,
offline and one compiler at a time, and looks in what the compiler
printed for each fixture for the code and the names the table gives,
and, where the table has the error at the name, for the name's place.
The chart that keeps every rule must compile, and a fixture the test
does not list fails it. No dependency is needed for that, and no
manifest or lock file is kept beside the sources, which a change of the
workspace's version would otherwise make stale. A mismatch of types
(`E0308`) is reported at the declaration as a whole: the call it stands
in is the macro's.

### S4 Coverage
`static COVER` holds a counter for: each state (times entered); each
initial transition and history row (times followed); each transition,
internal transition, `pass` and branch that ends an event or leaves it
to the parent (times taken); and each pair of a leaf state and a signal
that no state handled. Taking one calls the table's `hit`, or `miss`
for a pair, whose bodies are compiled only with `longshore_statechart`'s `cover` feature. A user turns it on in
its development dependencies; `longshore_statechart::COVER_ON` says
whether it is on, and the bench asserts that it is off, since one cargo
invocation that builds a user's tests and the bench together would turn
it on for both. Counters are atomic, since stateright's checker runs on
several threads. `COVER.read(&GRAPH)` gives `Counts`: the counts by row,
and the unhandled pairs that were met, each with its leaf's and its
signal's name, the names of signals being handed to the table when the
machine is declared. `Counts` of several runs add up, and name the rows
with a counter that were never taken. `COVER.reset()` clears the table.

- **One table a machine type, in a process.** Every machine of the type
  counts into it, so nothing is per replica, and two tests of one binary
  that dispatch the same type would mix their counts. So counts are read
  only by a **coverage run**: a test target of its own, `harness =
  false`, that runs its models one after another, reads the table after
  each checker has joined its threads, and resets it. Ordinary tests
  never read counts.
- **Taken means executed.** stateright runs a step and then drops a
  successor outside its boundary, so a branch whose every execution led
  out of bounds is counted. What shows that a scenario's result was
  seen is each model's reachability property (`vsr-checking.md`), not
  the count.
- **Counts are not stable numbers.** A checker replays steps to rebuild
  paths, and stops early when its properties are decided. A coverage run
  writes `model/<machine>.<model>.cover.txt` and their union
  `model/<machine>.cover.txt` as build output, not committed; what it
  holds to is which rows were never taken.
- A coverage run fails when a row it names (`GRAPH.find`) was not taken,
  and when it names a row that has no counter: `find` with a path that
  stops at a choice gives the choice's head, which no dispatch returns
  and nothing counts.
  `Coverage::new(machine, &GRAPH, &COVER, dir)` is the run: `model(name,
  &[rows], || ..)` clears the table, runs the model, reads and clears
  again, writes the model's file and notes each named row not taken;
  `finish()` writes the union and gives it, or what failed, line by
  line. The files are the machine's drawing with counts (S5).
- Pairs of transitions, and transitions by the leaf they were inherited
  in, are computed by the harness from `machine.leaf()` before a
  dispatch and the `Tran` it returns, not stored by the machine.

### S5 The drawing
`longshore_statechart::draw(GRAPH.rows(), &View)` returns the drawing as
text, by the paper's section 2.11, with no search:
1. the rows in model order, skipping the contents of folded states;
2. each row's depth: a state's items one deeper than the state, a
   choice's branches one deeper than the choice;
3. the labels measured, the lanes to the right of the widest;
4. each transition's target row: its target's rail, or that of the
   outermost folded state hiding it; transitions whose source is hidden
   dropped;
5. transitions grouped into nets by target row (into history a net of its
   own; a history transition whose target is hidden joins the folded
   state's net and ends in an arrow), and nets assigned to lanes shortest
   range first, nets of one length in the order of their first rows, each
   into the innermost lane free over its whole range;
6. rows, rails, lanes and their glyphs drawn in box-drawing characters.

`View` holds: the states folded, by name; a level, every state at which
or deeper is folded, the top states being at level 1; whether briefs of
actions are shown; and optionally counts. Choices are not folded. The text is deterministic: the same rows
and view give the same bytes on every host, each line without trailing
blanks and ended by a line feed, the last too.

**Characters and spacing.** One row a line. A depth is two columns. A
state that has anything two depths or more below it (a substate's items,
or a choice's branches) has a guide: `│` in its own column on every row
it contains. Top-level items and the rows of other states are indented
with spaces. Then the label. A row is measured as its indentation and
label, three columns more if it is an internal transition, one more if
a line starts from it, so that no line touches a label, and two more if
it is a state, so that its rail shows before the first lane; the lanes
begin one column after the widest row, and a lane is two columns, the
innermost first. Without briefs a row is its label alone (`entry`,
`exit`, its triggers); a guard keeps its brief, which is its name. A
transition into the history of a state that is folded but shown keeps
its own net and its `H`; only one whose target is hidden joins the
folded state's net.

| Row | Label | To its right |
|---|---|---|
| The machine's initial transition, and a state's | `●`, then ` / brief` | A line to its lane |
| A state | its name; ` …` after it if folded | Its rail, `═`, from one column after the label to the last lane |
| `entry`, `exit` | `entry / brief`, `exit / brief` | – |
| `history` | `H` (shallow), `H*` (deep) | A line to the lane of its default |
| A transition | `SIG, SIG`, then ` / brief` | A line to its lane |
| An internal transition | the same | ` ─■` after the label |
| `pass` | the same, then ` ↑` | – |
| A choice | its triggers, or its guard, then ` / brief` | Nothing; its branches are the rows below, a depth deeper |
| A branch | `[guard brief]` or `[else]`, then ` / brief` | As its outcome's |

A brief is the method's name with spaces for underscores. A line is `─`
from the column before the first lane to its own lane. In a lane's
column: `┐` where a line turns down into it, `┘` where one turns up,
`┤` where one joins a lane that goes on both ways, `│` where the lane
passes, a rail or another line giving way to it; on its target's rail
`▼` where it arrives from above only, `▲` from below only, `◆` from
both, and `H` in place of those for a net into history, shallow or deep.

With counts, each row that has a counter (S4) ends in its count, in a
field that starts two columns after the last lane's, right-aligned in
eight columns or as wide as it is, and ` !` after a count of zero; after the drawing, one line
for each unhandled pair that was met: `unhandled  leaf  SIGNAL  count`,
in model order of the leaf, then the signal's index.

```rust
statechart! {
    machine Log, context Core, event Ev, signal Sig;
    initial -> closed;
    state closed {
        OPEN -> scanning / read_record;
    }
    state open {
        entry / count_open;
        initial -> writing;
        FAIL -> closed;
    }
    state scanning : open {
        ENTRY_READ {
            [chain_holds] / take_entry;
            [else] -> writing;
        }
    }
    state writing : open {
        SYNCED / raise_flushed;
        CLOSE -> closed;
    }
}
```
```
●                                  ─────┐
closed ═════════════════════════════════◆
  OPEN / read record               ─┐   │
open ═══════════════════════════════│═══│
│ entry / count open                │   │
│ ●                                ─│─┐ │
│ FAIL                             ─│─│─┤
│ scanning ═════════════════════════▼═│═│
│ │ ENTRY_READ                        │ │
│ │   [chain holds] / take entry ─■   │ │
│ │   [else]                       ───┤ │
│ writing ════════════════════════════▼═│
│   SYNCED / raise flushed ─■           │
│   CLOSE                          ─────┘
```
Three nets: into `scanning` (rows 3 to 8, the shortest, innermost),
into `writing`, and into `closed`, whose lane arrives at its rail from
above and from below. `open` and `scanning` have guides; `closed` and
`writing` have nothing two depths below them. The drawing was made by a
script from the rules above, not by hand. The snapshots of task 3.1,
reviewed against the paper's figures, are the reference for what this
example does not show.

### S6 Snapshots and the export
- `longshore_statechart::check_drawing(GRAPH.rows(), &View, path)`
  compares the drawing with a file and fails on a difference; with
  `LONGSHORE_REDRAW=1` it rewrites the file instead. Each machine keeps
  `model/<machine>.txt`, committed and reviewed with the declaration.
- `longshore_statechart::to_qmodel("Machine", GRAPH.rows())` gives a
  QModel file, `qmodel-1`, laid out as the reference implementation's
  `models/` files are, the machine a class of the name given, with
  guards and actions as their briefs in comments and no code; or the
  first name the format does not take, which takes letters of ASCII,
  digits and `_` (a raw identifier is written without its `r#`), and
  takes no signal named `CATCH_ALL`, its trigger of any signal. A
  signal's outcomes are put in the format's terms, which has no `pass`
  and no choice of `[else]` alone:
  - a choice of `[else]` alone is its `[else]`'s outcome, the actions of
    the two in one block;
  - a choice every outcome of which is `pass` is a `pass`;
  - an `[else]` that is a `pass` is left out, since a choice without
    `else` leaves the event to the superstate there;
  - a guard that is a `pass` has no like, and is a branch whose action
    says so;
  - a state without a row is one element, closed where it opens.

  The exports of the crate's test machines are kept as snapshots, and
  validate against the published schema (`xmllint --schema
  schema/qmodel-1.xsd`, run by hand: the schema is not kept here).
- There is no rewriting of the declaration. The first draft's canonical
  text (`to_source`, `check_source`) could not keep a declaration's
  comments, since `GRAPH` holds none. What it was for is met otherwise:
  the order of states is checked when the crate is compiled (S3), and
  the drawing is the reviewed form.

### What the review changed
The review (task 0.2) compiled the spike in a workspace with the root's
lints, from another crate, on 1.89 and 1.100. It found four things that
blocked building, and gaps:

| Finding | Met by |
|---|---|
| A signal handled twice is not refused from another crate: the lint is silent in an external macro | Checked by `checked()` (S3) |
| A doctest's `compile_fail,E0xxx` does not check the code on stable | Fixtures and a test that runs `cargo check` on them (S3) |
| A `const GRAPH` holding counters is refused by 1.89 | `static COVER` beside the machine (S2, S4) |
| Explorations of one binary run in one process, so one table mixes counts | Coverage runs: their own targets, models in sequence (S4) |
| History: "first entry through history" was wrong, the memory was written at exit and put dead state into the hash, shallow was underspecified | S1: remembered when a substate is entered; the three cases stated |
| The transition action's place, and the cases where the target is the source, above it or below it | S1: the table, and the order |
| A choice always consumed its event, so `qhsmtst` could not be transcribed | `pass` (S0, S1) |
| No action before a nested choice; no way to name a signal and do nothing | S0 |
| Initial transitions: order of actions, deeper targets; `start` | S1 |
| Guards could change the context; a guard could stand as an action | S2, S3 |
| Generic contexts | The context is concrete (S0) |
| Declaration order against model order | They are one (S0, S3) |
| Fixed names, visibility, lints on the expansion, limits | S0, S2 |
| "A state never entered" was weaker than its name | Reachability from the top (S3) |
| The drawing: guides, the stub against the first lane, ties, folded targets, history on a rail, counts, trailing blanks, the example's input | S5 |
| Marks at dispatch overstate at a boundary; counts are not stable; no counters for states and initial rows; the feature turned on for the bench | S4 |
| The canonical text could not keep comments | Dropped (S6) |
| How a test names a transition; where the machine lives; `Signal` | S0, S2 |

### Settled after the second review
The reviewer checked the corrections (task 0.3), again by compiling:
ready to build on, with these settled. Each overrides what stands above
where the two differ.

1. **Order within a state.** A state's items stand in this order: `entry`,
   `exit`, `initial`, `history`, then its transitions as the modeler
   orders them. `checked()` refuses another order (`E0080`, naming the
   state), since rows are in declaration order and the drawing's order is
   the paper's.
2. **`Tran` is the library's**: `longshore_statechart::Tran`, with
   `row() -> u16`, re-exported into the chart's module. `GRAPH.find(…)`
   returns it and `dispatch` returns `Option<Tran>`. The module also gets
   `ROWS` and `STATES`. The machine, `State` and `Tran` derive `Clone`,
   `Copy`, `PartialEq`, `Eq`, `Hash`, `Debug`. `find` takes any trigger
   of a row; `GRAPH.state("name")` and `GRAPH.initial("name")` give the
   rows of a state and of its initial transition. `GRAPH.label(tran)`
   is a value that displays as `state.SIGNAL[guard][else]`.
3. **Generic contexts.** The header takes one optional item more,
   `generics [F: Format]`, placed on the generated functions; the
   context is then written with it, `context Core<'_, F>`. The machine,
   `GRAPH` and `COVER` stay without parameters. A context's lifetime is
   written `'_`. Guards are functions of the context type itself, not
   ones reached through `Deref`; actions are called as methods, and so
   may be. A machine lives beside its
   context, or in it as an `Option`, since `start` needs the context.
4. **The property test** runs random signals and random guard outcomes
   through the machines declared for the tests (the paper's three, the
   one of every kind, the pilot) against the interpreter; random graphs
   go to the interpreter and the drawing only.
5. **A coverage run** is a test target `<machine>_cover` with `harness =
   false`; or, where its models are written for a harnessed test binary
   (the pilot's are: an unharnessed target that includes them is held to
   the lints of code that is no test), a test of that binary that is
   not run with the others, run by a test that is: it starts the binary
   again with that one test alone, which is the process of its own S4
   asks for. The rest holds for the first form. It takes model names as arguments and runs all with none,
   ignores the arguments libtest would take, and writes its cover files
   under the target directory. As built, both coverage runs
   (`chart_cover` and `longshore_wal`'s `cover::`) run under a plain
   `cargo test`, not only under `--cfg longshore_explore` nor from
   `scripts/test-explore.sh`: they are quick enough, and a row no model
   takes fails where it is changed. The explorations of a machine keep
   their own cases (*Questions settled*, 2).
6. **`pass`** is refused with an action anywhere on the path from the
   trigger, and as a signal's whole outcome (`SIG pass;`), which says
   what leaving the signal out says. Its row is counted, and the
   parent's outcome is what `dispatch` returns. It is drawn as ` ↑` to
   the right of the label, where an internal transition's stub stands,
   and measured as two columns more.
7. **The transition's action** is the action of the outcome that has the
   target: it runs between the exits and the entries. An action before a
   choice runs before the choice's guards, and so before any exit.
8. **The drawing.** A level folds every state at that level or deeper,
   top states at level 1. Guides are judged among the rows shown. A
   folded state is marked ` …` whether or not it hides a row. With `W`
   the widest row's width, a line starts in column `W` and lane `k`,
   from 1, stands in column `W + 2k − 1`, columns from 0. A count's field
   starts two columns after the last lane's. A history row counts the
   times its default was taken.
9. **Fixtures** are source files, one for each rule
   (`tests/fixtures/bin/<rule>.rs`), beside a library they share. The
   test makes them a package of its own in a directory under the target
   directory, with an empty `[workspace]` table and the crate as its
   one dependency, and runs `cargo check --offline --bins --keep-going`
   on it once, one compiler at a time. As first settled, the package and
   its lock file were kept with the sources and each rule checked by a
   run of its own with `--locked`; building it showed that the lock
   file names the crate's version, so that a change of the workspace's
   version would fail every fixture, and that one run is enough.
10. The grammar's error for a choice names its state and trigger, by
    `concat!` and `stringify!`. The recursion limit is the compiler's
    message, not the crate's. Only the toaster's lane count is held to
    the paper's.

### What the review of the first group found
An independent reviewer wrote S1 a second time as an interpreter, ran
`qhsmtst` against QP's log, probed thirty-three declarations and made
twenty-five changes to the code by hand. It found no divergence of the
dispatch, the histories, `pass`, the choices, the identities or the
counters from S1, S2 and S4. What it found, and what was done:

| Found | Done |
|---|---|
| With `cover` off, the library failed the workspace's lints, unseen: the crate's tests turn the feature on for every target | Fixed; the library is linted alone, without its tests' features |
| `GRAPH.label` dropped the trigger of a row 16 or more choices deep | A branch more than 15 choices deep is refused (S3), and one 15 deep is tested |
| A target that is no state was reported at the name only for a transition and a parent | Also for the machine's and a state's initial transition and a history's default |
| A parent that is no state was said to be declared later | It is said to be no state |
| A choice without a branch was reported twice, once by the rule for `pass`; a branch that is no branch was reported as a choice that does not end in `[else]` | Each is reported once, by its own rule; fixtures hold what must not be printed, too |
| The expansion's `Some`, `None` and `Option` were a chart module's own if it had any | Written by their paths |
| Twenty-one of the twenty-five changes passed the crate's tests | The property tests against an interpreter (task 3.2) fail for the twelve that change what a machine does or counts; fixtures and tests were added for the rest: two exits, initials or histories, `SIG pass;`, an initial transition to its own state, states that only lead to each other, a branch into a history not declared, the notation's words as a guard and as an entry action, a graph of fewer rows than counted, 255 states, 15 levels and 15 choices kept and run, and rows of two signals that are a choice and an internal transition |

### What the review of the second group found
An independent reviewer wrote S5 a second time, from the contract's text
alone and in another language, and compared it with the crate on every
snapshot and on 11,053 drawings of 380 machines, whole, folded, by level
and with counts: the same bytes, but for points where the contract's own
sentences differed (the fold mark, the level's number, the count's
column), which had been settled by then. It validated 380 exports
against the schema and ran 267 mutants and eleven changes by hand. What
it found, and what was done:

| Found | Done |
|---|---|
| A snapshot longer or shorter than the drawing, or ended otherwise, was refused without showing a line | The first line that differs is shown as each side has it, or as none |
| The export: a guard or an `[else]` whose whole outcome is `pass` was written as one that handles the event; a choice of `[else]` alone was written as an `else` without a `choice`, which the reference's checker refuses | A signal's outcomes are made a tree and put in the format's terms (S6) |
| The export wrote any name as it stood, a class name with `<` or a state named `été` or `r#loop` among them | A name the format does not take is refused; a raw identifier loses its `r#` |
| Unhandled pairs given out of their order were drawn so | `Counts::new` puts them in order |
| A coverage run none of whose models was asked for passed | It fails: no model ran |
| `draw` of a slice that is no machine could index out of it | It cannot |
| Tests: two nets that meet on a rail, ties by first row, a history transition into a hidden state, a folded state with nothing to hide, rows of several signals, sums of pairs, what was never taken, the two clearings of a coverage run, files of an earlier run taken for this one's | A machine and a snapshot for each of the first four (`tests/charts/nets.rs`), and a test for each of the rest |
| A rule on nets of one length and one first row, which cannot occur | Taken out of S5 |

### What the review of the third group found
An independent reviewer wrote a machine of thirteen states and held the
crate and the interpreter to its own reading of S1, event by event:
transitions to the source, to a state one and two above it, to a
sibling, to a state two below it and to an active one; shallow and deep
history from outside, into an active state above the source and below
it, and a deep default with substates, before and after it remembers;
`pass` through three levels to no state; actions before nested choices.
Both did what S1 says, and agreed over 2,000 random walks. It ran
`qhsmtst` against QP 8.1.5's own log in its order, compared the
transcriptions and their exports with the reference implementation's
models, and made forty-seven changes to the code by hand. What it found,
and what was done:

| Found | Done |
|---|---|
| A transition into the history of an active state, the source or a state above it, was in no test machine: ignoring the history there passed every test | `L` in `s12` and `s21` of the machine of every kind, into the shallow history of `s1` and the deep history of `s`, held by a unit test and run beside the interpreter |
| The log `qhsmtst` was held to was QP's lines in an order of the test's own, and its comment spoke of topologies the log does not reach, of which there were none | QP's file (`posix-win32/qhsmtst/log.txt` of `qpc-examples`, QP 8.1.5), verbatim and in its order, then the `D` sequence as before |
| No net took the innermost of two free lanes, so taking the outermost passed every test | A machine and its snapshot where it matters (`nets.inner.txt`); and the property that a net in lane `k` meets, in each lane inside it, a net over its range placed before it |
| No drawing had a net into a history from above: the random graphs entered only histories declared before the source | A machine and its snapshots, whole and folded (`nets.above.txt`, `nets.above.p.txt`); histories decided before the rows, so a transition enters any of them |
| No transition entered sixteen states at once, so a path cut one short passed | `D -> l15` from `out` in the machine at the limits |
| Graphs at random were at most four levels deep, of one signal a row, with no `[else]` that leaves the event to the parent, and their walks drew mostly the padding signals, which do nothing | One graph in eight tall, half of those a chain to the deepest level; rows of two signals; `[else] pass` once some outcome does not pass; walks drawing the states' signals and one padding signal; at the same run time |
| The export wrote a signal named `CATCH_ALL`, which in the format is the trigger of any signal; no test gave a signal's name the format does not take, nor a guard whose choice passes on every branch | `CATCH_ALL` refused (S6); tests of both names; that guard in the export's snapshot |
| The models' MIT notice was cited, not kept; `random.rs` and `fixtures.rs` were over 400 lines | `tests/LICENSE-ai-statechart`, the notice verbatim, pointed to by the chart files; the files split |

### What the review of the fourth group found
An independent reviewer compared the log's machine with the seven
assignments it replaced, at every place a signal is sent and against the
preconditions there, and the actions with what went with the
assignments, field for field and in order; it found them the same. It
ran the bench and the compile-time script (the ratios and times within a
few percent of those recorded), compiled and ran every example of
`docs/statechart.md` in a scratch crate (drawings, trace, messages and
counted file the code's to the byte), held the page's table of S3 to the
fixtures, and made seven changes to the code by hand, of which one, a
redundant clearing of a hold in `begin`, went unnoticed and changes
nothing. What it found, and what was done:

| Found | Done |
|---|---|
| `held.REPAIRED` was said to be reached by the exploration of holds, through its case `repaired`; that case is any repair reported, a partial one among them, and `held` can never take the row, its log being held for its table block too. No campaign repairs, yet the units reach the row | A model of the coverage run of its own, `repairs`: a log that lost one of five entries found held and repaired whole, for each of ops 2 to 5, which must take `held.REPAIRED`. No row is left untaken; dropping the model fails the run |
| The run took four of the nine campaigns, and the page said it took the campaigns | All nine, each some 0.6 to 1 s at 40 seeds in a debug build, `repairs` 13 ms, the run some 6.5 s; `Silent`, `Opening` and `Sectors` also held to finding a log held |
| Unhandled signals were counted and written, never held to: an event the machine did not take, where the assignments had set the state regardless, passed unseen | The run holds its unhandled pairs to a list, empty; an `ADDED` planted before an opening's `FOUND` fails it, naming `free` and `ADDED` |
| The declared machine's lead over the hand-written one was put down to its table of parents; the hand-written machine given such a table is no faster (46.53 µs against 45.32 µs) | The explanation removed from the results and the page: the reason is not found, the comparison is weaker evidence than it looks, and the flattened `match` is the floor |
| The search of the assembly for `COVER` had no positive control | With `cover` on, the same search finds 115 references; recorded, and the spec's scenario says what was checked, not "the same code as without marks" |
| The spec's export scenario still opened the export in the reference editor; the proposal and the `model-checking` delta had the explorations report coverage from the graph and a coverage run be a target of its own; 4.1's title had the hand-written cases retired | Each made what the owner decided on 2026-12-08 and item 5 of *Settled after the second review* allow |
| The page called `pass` allowed only in a choice though the grammar takes `SIG pass;`; its `E0080` excerpt was of another file than its door; it said every rule had a fixture, the recursion limit having none; `kept` went unexplained; the crate's README said it was being built | Each corrected; the limit measured, 110 items compiling and 125 not |
| `slot()` read `kept` as free, and an action would see the state before its event; both harmless today, neither said | Comments in `life.rs`, no change of behaviour |

## The checks of this change
- **The paper's examples** declared as test machines (toaster, PELICAN,
  `qhsmtst`), `qhsmtst` with `pass` where QP leaves an event to the
  parent: their drawings match snapshots made once and reviewed against
  the paper's figures row by row. The toaster's nine transitions and six
  nets take five lanes, as the paper states; where a machine's choices
  gain an `[else]` row the paper's figure does not have, a net can be a
  row longer, so for PELICAN and `qhsmtst` the lanes are the algorithm's,
  recorded with the snapshot and compared with the paper's five.
- **Semantics**: a test machine of every kind of transition, the order of
  exit actions, the transition's action and entry actions checked against
  S1's table for every relation of source and target; history, shallow
  and deep, on first entry, after an exit, and into an active state;
  `pass`; property tests (Hegel) of random graphs dispatching random
  signals against an interpreter of `GRAPH` written from S1.
- **Compile-time checks**: a fixture for each row of S3, checked by the
  code and the names the compiler prints (S3).
- **Coverage**: marks counted with `cover`; without it, the dispatch's
  code has no reference to the counters (the bench's assembly, searched
  by hand, with the search's positive control recorded); unhandled
  signals counted by leaf; a coverage run that fails when a row it names
  is not taken.
- **The pilot**: `longshore_wal`'s log machine declared with `statechart!`,
  its coverage run reporting from `GRAPH` and writing its observed
  drawing; the explorations keep their cases listed by hand (*Questions
  settled*, 2).
- **Speed**: dispatch through `statechart!` against the same machine
  written by hand in the same shape, a `match` a state that falls through
  to its parent and calls exits and entries itself, in `longshore-bench`:
  the medians of five runs within each other's ranges. A hand-written
  `match` flattened by leaf is measured beside them and reported, not held
  to. And the cost of compiling: the time to build the pilot's
  declaration and one the size of `add-vsr`'s replica, generated for the
  bench.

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
- The QModel export names the framework `qpc`, since the published schema
  takes no Rust framework, and says in the file's `doc` element that it
  is not the machine's; with that, the exports validate (S6).

## Questions settled
The questions this design and its building left open, answered. None is
open.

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

2. **Do the log's explorations retire the cases they list by hand for
   rows of `GRAPH`? No (the owner, 2026-12-08).** The thirteen explorations
   run side by side in one process, where the machine's counts are one
   table, so a row taken by one would count for all. Holding each to its
   rows would put each in a process of its own, in
   `scripts/test-explore.sh` and in CI's shards, for no case the lists
   miss: the coverage run (`wal_model`'s `cover::`) reports from `GRAPH`
   every row no model of it takes. The lists stay.

3. **Is the export opened in the reference implementation's editor? No
   (the owner, 2026-12-08).** The script's check stands for it: the
   exports validate against `qmodel-1.xsd` and are, without block texts
   and documentation, element for element the models they came from.

## Evaluation against the Miniature Guide to Critical Thinking

| Element or standard | Finding on the first draft | Where it is met |
|---|---|---|
| Implications, significance | The module was to live in `longshore_common`, which is published: an unfinished public macro would ship on crates.io | A crate of its own, `publish = false` (*Decisions*, *Alternatives considered*) |
| Breadth, fairness | Existing Rust crates for hierarchical machines were not weighed | *Alternatives considered*: `statig`, `smlang` |
| Logic, completeness | A choice without `else` and no guard true did nothing, with no identity, so that outcome was neither drawn nor counted | Every choice ends in `[else]` (grammar, S3) |
| Completeness | A signal no state handled went uncounted, so a protocol's ignored messages were invisible to coverage | Counted by leaf (S1, S4) |
| Accuracy | "Every build that runs tests turns `sim` on" was not true of every crate, and a published feature would gate a debugging aid | The crate's own `cover` feature, turned on by users' development dependencies (S4) |
| Logic | One counter table per machine type is shared by tests that run side by side in one process, mixing their counts | Reported models run one after another, or in separate processes (S4) |
| Accuracy | A `compile_fail` doctest passes for any error, so a check failing for the wrong reason would go unnoticed | Each has a fixture whose compiler output is read for its code and its names, since a doctest's code is not checked on stable (S3) |
| Precision | "Within noise" was not defined | Medians of five runs, each within the other's range |
| Assumptions | A token-munching macro's compile time at the replica's size was assumed acceptable | Measured at that size; the procedural macro is the fallback (*Risks*) |
| Accuracy | The export's `framework="qpc"` was presented as a formality | Stated as untrue of the machine, and the file's use limited to drawing (S6) |

