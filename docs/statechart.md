# State machines declared once

`longshore_statechart` turns one declaration of a hierarchical state
machine into four things: its dispatch, as static `match`es; its graph, a
constant table of its rows; counters of which rows a run took; and its
drawing, as text. The notation is M. Samek's Linear Statechart Notation
("State Machine Modeling for the AI Era: The Linear Statechart Notation",
2026, `doi.org/10.5281/zenodo.24519411`), in which each line states one
fact and a machine reads as an outline.

This page describes the declaration, what a machine does with an event,
what the compiler refuses, how to read and review the drawing, coverage,
the QModel export, the cost, and what the crate does not do. Its contract
is the "The contract" section of
`openspec/changes/archive/2026-12-08-add-statechart/design.md`.

The crate is built and tested, and `longshore_wal` uses it for a log's
life. It is not published and not part of the `longshore` facade; it
will be published when a published crate needs it.

## Setting it up

The crate has no dependencies. The macro and the machine types are always
built. Two features add the rest, and are meant for development
dependencies only:

| Feature | What it adds |
|---|---|
| `cover` | The counting. Without it the counters are never touched and the marks compile to nothing |
| `draw` | `draw`, `View`, `check_drawing`, `to_qmodel` and `Coverage` |

In a crate of this workspace:

```toml
[dependencies]
longshore_statechart.workspace = true

[dev-dependencies]
longshore_statechart = { workspace = true, features = ["cover", "draw"] }
```

## A first machine

A door. It is `opened` or `shut`; when shut, it is `closed` or `locked`.
Locking turns the bolt; unlocking with the wrong key is refused; a knock
is answered, except on a locked door at night.

```rust
use longshore_statechart::{signals, Event};

signals! {
    /// What can happen at the door.
    pub enum Sig { OPEN, CLOSE, LOCK, UNLOCK, KNOCK }
}

/// One thing that happens at the door: its signal, and the key used.
#[derive(Clone, Copy, Debug)]
pub struct Ev {
    pub sig: Sig,
    pub key: u32,
}

impl Event for Ev {
    type Signal = Sig;
    fn signal(&self) -> Sig {
        self.sig
    }
}

/// The context: what the door knows, and what it did.
#[derive(Debug, Default)]
pub struct Door {
    pub code: u32,
    pub night: bool,
    pub did: Vec<&'static str>,
}

impl Door {
    // Guards: `&self` and the event, a `bool`.
    fn right_key(&self, ev: &Ev) -> bool {
        ev.key == self.code
    }
    fn at_night(&self, _: &Ev) -> bool {
        self.night
    }
    // Entry and exit actions: `&mut self` alone.
    fn latch(&mut self) {
        self.did.push("latch");
    }
    fn unlatch(&mut self) {
        self.did.push("unlatch");
    }
    // Actions of transitions: `&mut self` and the event.
    fn turn_bolt(&mut self, _: &Ev) {
        self.did.push("turn bolt");
    }
    fn draw_bolt(&mut self, _: &Ev) {
        self.did.push("draw bolt");
    }
    fn refuse(&mut self, _: &Ev) {
        self.did.push("refuse");
    }
    fn answer(&mut self, _: &Ev) {
        self.did.push("answer");
    }
    fn stay_quiet(&mut self, _: &Ev) {
        self.did.push("stay quiet");
    }
}

/// The door's machine, in a module of its own.
pub mod door {
    use super::{Door, Ev, Sig};
    use longshore_statechart::statechart;

    statechart! {
        machine Machine, context Door, event Ev, signal Sig;
        initial -> shut;

        state opened {
            CLOSE -> shut;
        }
        state shut {
            entry / latch;
            exit / unlatch;
            initial -> closed;
            KNOCK / answer;
        }
        state closed : shut {
            OPEN -> opened;
            LOCK -> locked / turn_bolt;
        }
        state locked : shut {
            UNLOCK {
                [right_key] -> closed / draw_bolt;
                [else] / refuse;
            }
            KNOCK {
                [at_night] / stay_quiet;
                [else] pass;
            }
        }
    }
}
```

Using it:

```rust
use door::{Machine, State, GRAPH};

let mut cx = Door { code: 7, ..Door::default() };
let mut m = Machine::start(&mut cx);
assert_eq!(m.leaf(), State::closed);

let t = m.dispatch(&mut cx, &Ev { sig: Sig::LOCK, key: 0 });
assert_eq!(t, Some(GRAPH.find("closed", "LOCK", &[])));
assert_eq!(m.leaf(), State::locked);
assert_eq!(cx.did, ["latch", "turn bolt"]);
```

And its drawing, which `draw` makes from the same declaration:

```text
●                               ─┐
opened ══════════════════════════│═══▲
  CLOSE                         ─┤   │
shut ════════════════════════════▼═══│
│ entry / latch                      │
│ exit / unlatch                     │
│ ●                             ───┐ │
│ KNOCK / answer ─■                │ │
│ closed ══════════════════════════◆═│
│   OPEN                        ───│─┘
│   LOCK / turn bolt            ─┐ │
│ locked ════════════════════════▼═│══
│ │ UNLOCK                         │
│ │   [right key] / draw bolt   ───┘
│ │   [else] / refuse ─■
│ │ KNOCK
│ │   [at night] / stay quiet ─■
│ │   [else] ↑
```

## The grammar

```text
chart    = "machine" Ident "," "context" Type "," "event" Type "," "signal" Type ";"
           [ "generics" "[" params "]" ";" ]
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

Element by element:

- **The header.** `machine Machine` names the machine's type. `context
  Door` is the type whose methods are the guards and actions.
  `event Ev` is what `dispatch` takes; it implements `Event`, which gives
  its signal. `signal Sig` is the signals' type, which implements
  `Signal`; `signals!` declares such an enum, with `Clone`, `Copy`,
  `PartialEq`, `Eq`, `Hash` and `Debug` already derived (do not derive
  them again). Signals in capitals are allowed: `signals!` adds the lint
  attributes they need.
- **`generics [S: Sink];`**, optional, for a context that is generic. The
  parameters go on the generated functions, and the context is written
  with them: `context Lamp<S>`. A context's lifetime is written `'_`. The
  machine, `GRAPH` and `COVER` have no parameters
  (`crates/longshore_statechart/tests/charts/lamp.rs`).
- **`initial -> shut;`** The machine's initial transition: where `start`
  goes. It may have an action, `initial -> shut / setup;`.
- **`state closed : shut { ... }`** A state and its parent. There are no
  nested blocks: every state is declared at the top of the macro and
  names its parent, so a state's block is flat however deep the state
  lies. A state without `:` is a top state.
- **The order of states** is the order of the outline: a state comes
  after its parent, and a state's substates follow it before any state
  that is not below it. Declaration order is model order: the drawing
  shows the rows in the order written.
- **Inside a state**, in this order, each at most once: `entry / action;`,
  `exit / action;`, `initial -> substate;` (with an optional action),
  `history shallow -> substate;` or `history deep -> substate;` (the
  target is the default, taken when nothing is remembered). Then the
  transitions, in the order you choose.
- **A transition** is one or more signals, then its outcome:
  - `OPEN -> opened;` goes to a state; `CLOSE -> doorClosed history;`
    enters a state through its history; either may end in `/ action`.
  - `KNOCK / answer;` is an internal transition: the action runs and no
    state changes. `KNOCK;` is an internal transition that does nothing:
    the signal is consumed.
  - `pass` leaves the event to the parent (see *Semantics*). The
    grammar takes `KNOCK pass;`, but a rule refuses it, since a state
    that leaves a signal to its parent as all it does with it need not
    name the signal (*The checks*): `pass` is of use only as a branch of
    a choice whose other branches handle the event.
  - `Turn, Tap -> dim;` is one row for either signal.
- **A choice** is a block of branches, tried in order: `[guard]` and an
  outcome, then `[else]` and an outcome. Every choice ends in `[else]`,
  even one that does nothing (`[else];`) or leaves the event to the
  parent (`[else] pass;`): every outcome of a choice is a row of its own,
  drawn and counted. A branch's outcome may itself be a choice, and an
  action may stand before a choice: `SIG / note { [a] -> x; [else]; }`.
- **Names.** `entry`, `exit`, `initial`, `history`, `shallow`, `deep`,
  `else` and `pass` are the notation's words; no state, signal, guard or
  action may be named by one.

What the methods look like:

| Method | Signature |
|---|---|
| Guard | `fn(&self, &Ev) -> bool` |
| Action of a transition, of a branch, or before a choice | `fn(&mut self, &Ev)` |
| Entry, exit, and initial action (the machine's and a state's) | `fn(&mut self)` |

A guard takes `&self`, so it cannot change the context. Guards are called
as `<Door>::right_key(&*cx, ev)`, so they must be methods of the context
type itself; actions are called as methods, `cx.turn_bolt(ev)`, and may
be reached through `Deref`. A method's name is its brief in the drawing,
with spaces for underscores: `turn_bolt` is drawn `turn bolt`.

### What the macro gives the module

Declare a chart in a module of its own. It adds to that module, all
public and documented:

| Item | What it is |
|---|---|
| `Machine` (the name the header gives) | The machine: its current leaf and what its histories remember. `Clone`, `Copy`, `PartialEq`, `Eq`, `Hash`, `Debug`. `Machine::start(&mut cx)`, `m.dispatch(&mut cx, &ev) -> Option<Tran>`, `m.leaf() -> State` |
| `State` | An enum of the states, named as declared |
| `GRAPH` | The machine as data: a `Graph<ROWS>` of its rows in model order |
| `COVER` | The machine's counters (see *Coverage*) |
| `ROWS`, `STATES` | The number of rows and of states |
| `Tran` | Re-exported from `longshore_statechart` |

The module also holds two private items, `TABLES` and `ALL`. Because
`Tran` is re-exported there, a `use longshore_statechart::Tran;` in the
same module names it twice; leave it out.

A transition's identity is a `Tran`: the index of its row in `GRAPH`.
`GRAPH` finds rows by name, and is what a test uses to name a transition:

| Call | Gives |
|---|---|
| `GRAPH.find("locked", "UNLOCK", &["right_key"])` | The row of a state's signal, through the guards on the way (`"else"` among them). Any trigger of a row finds it |
| `GRAPH.seek(...)` | The same, as an `Option` |
| `GRAPH.state("locked")` | A state's row, which counts its entries |
| `GRAPH.initial("shut")`, `GRAPH.initial("")` | A state's initial transition; the machine's for `""` |
| `GRAPH.history("doorClosed")` | A state's history row |
| `GRAPH.label(t)` | A value that displays as `locked.UNLOCK[right_key]` |

These are `const fn`s. A name the machine does not have stops the build
when the call is in a `const` context
(`const T: Tran = GRAPH.find(...);`), and panics anywhere else, since a
test that names a row that is not there tests nothing.

The machine is a small `Copy` value, so a protocol state that holds it
can still be cloned and hashed by a model checker. A context that keeps
its machine in a field holds it as an `Option`, since `start` needs the
context: copy it out, dispatch, and put it back. That is what
`longshore_wal` does (*A real use*, below).

## Semantics

**Start.** `Machine::start(&mut cx)` is the only way to make a machine.
It runs the machine's initial action, enters the target from the
outermost state down, and follows initial transitions to a leaf.

**One event runs to completion.** `dispatch` runs one event wholly and
returns the `Tran` of the outcome that ended it, or `None` if no state
handled the signal. Actions cannot dispatch: the context is borrowed.

**Lookup.** The signal is looked up in the current leaf, then in each
parent in turn. The first state that names the signal handles it,
whatever its guards say: the guards are tried in order and `[else]` takes
what none did. So a state that names a signal hides its parents' handlers
for it. The one way back is `pass`: it leaves the event to the parent, as
if this state had not named the signal; in a top state it leaves the
event unhandled. A signal no state handles is ignored, and counted
against the current leaf.

**A transition.** With the machine in a leaf at or below `S`, the state
that handles the signal, and `T` the target:

| `T` is | Exited, innermost first | Entered, outermost first |
|---|---|---|
| `S` itself | the leaf up to and including `S` | `S` |
| below `S` | the leaf up to, not including, `S` | from below `S` down to `T` |
| above `S` | the leaf up to, not including, `T` | nothing |
| elsewhere | the leaf up to, not including, the least common ancestor of `S` and `T` | from below that ancestor down to `T` |

A state is exited only if it does not contain the target, except for a
transition to itself. The order is: **exit actions, then the transition's
action, then entry actions**. This is UML's order; QP, the notation's
reference framework, runs the action first. Then, from `T`: its history
if the transition was `-> T history`, otherwise its initial transition,
followed until a leaf is reached.

**An initial transition** runs when its state is where a transition, or
another initial transition, came to rest. Its action runs after the
state's entry action; then the states from below it down to its target
are entered. The target may be any state below it, not only a direct
substate.

**History.** A state that declares history remembers, each time one of
its substates is entered, which one: the direct substate (`shallow`) or
the leaf (`deep`). Until one has been entered it remembers nothing.
`-> T history` exits and enters as any transition to `T` does, and then,
with `T` active:

- nothing remembered: the history's default, taken as an initial
  transition would be;
- shallow: the remembered substate is entered, and its initial
  transitions followed;
- deep: the states down to the remembered leaf are entered, running their
  entry actions and no initial action.

**Internal transitions** (`/ action;` and `;`) change no state and run no
exit or entry action.

**An action before a choice** (`/ action { ... }`) runs when the choice is
reached, before its guards, and so before any exit.

**`pass`** is counted as a row of its own; what `dispatch` returns is the
outcome the parent chose.

### A worked trace

The door above, with code 7. Each line is one call; "did" is what the
context recorded during it.

| Call | Handled by | Returns | Did | Leaf after |
|---|---|---|---|---|
| `start` | | | latch | `closed` |
| `LOCK` | `closed` | `closed.LOCK` | turn bolt | `locked` |
| `UNLOCK`, key 3 | `locked`, `[else]` | `locked.UNLOCK[else]` | refuse | `locked` |
| `KNOCK`, by day | `locked`, `[else] pass`; then `shut` | `shut.KNOCK` | answer | `locked` |
| `KNOCK`, at night | `locked`, `[at_night]` | `locked.KNOCK[at_night]` | stay quiet | `locked` |
| `UNLOCK`, key 7 | `locked`, `[right_key]` | `locked.UNLOCK[right_key]` | draw bolt | `closed` |
| `OPEN` | `closed` | `closed.OPEN` | unlatch | `opened` |
| `OPEN` | nobody | `None` | | `opened` |
| `CLOSE` | `opened` | `opened.CLOSE` | latch | `closed` |

`start` enters `shut` (its entry action latches), then follows `shut`'s
initial transition to `closed`. `LOCK` goes from `closed` to its sibling
`locked`: `closed` is exited and `locked` entered, and `shut`, which
contains both, is left alone. `OPEN` leaves `shut`, so its exit action
unlatches. `CLOSE` targets `shut` itself: `shut` is entered and latches,
and its initial transition takes the machine on to `closed`.

## The checks

Every rule of the notation is checked when the crate that declares the
machine is compiled. A broken rule is a compile error; there is no
run-time check.

Mistakes in names and types are caught by the compiler itself, at the
name where it can. Mistakes of the macro's grammar are the macro's own
messages. The rules that need the whole graph are checked by
`GRAPH`'s `checked()`, which runs in a `const` block and stops the build
with `E0080` and a message made of the declaration's names. With the
door above as a crate's `src/lib.rs`, and `shut`'s `KNOCK / answer;`
changed to `KNOCK pass;`, the compiler says (trimmed of the notes that
follow, which point into `longshore_statechart`):

```text
error[E0080]: evaluation panicked: state `shut` leaves `KNOCK` to its parent as all it does with it
   --> src/lib.rs:68:5
    |
 68 | /     statechart! {
 69 | |         machine Machine, context Door, event Ev, signal Sig;
 70 | |         initial -> shut;
...   |
 95 | |     }
    | |_____^ evaluation of `door::GRAPH` failed inside this call
```

An `E0080` points at the declaration as a whole, so read the message for
the state. `checked()` stops at the first broken rule: fix it, and the
next one, if any, shows.

| Rule broken | Reported as |
|---|---|
| A target, a parent, an initial transition's target or a history's default that is no state | `E0599` at the name; a parent also `E0080`: state `a` has a parent that is no state: `nowhere` |
| An unknown guard or action | `E0599` at the name |
| An unknown signal | `E0599` at the name |
| A guard or action with the wrong arguments (an entry action that takes the event, say) | `E0061` at the name |
| A guard whose result is not `bool`; a guard that takes `&mut self`; a guard where an action belongs, or an action where a guard belongs | `E0308`, at the declaration |
| A choice that does not end in `[else]`, that has a branch after `[else]`, or that has no branch | a choice ends in `[else]`: state `a`, signal `A` |
| A fragment that is no item, or a branch that is no branch | The compiler's "no rules expected", at the token |
| A state declared twice | `E0428` |
| A signal named twice in one state, in one row or in two | `E0080`: state `a` handles `A` twice |
| Two guards of one name in a choice | `E0080`: state `a` has guard `ok` twice in a choice |
| Two `entry`, `exit`, `initial` or `history` items in a state | `E0080`: state `a` has two entry, exit, initial or history items |
| A state's items out of order | `E0080`: the items of state `a` stand out of order: entry, exit, initial, history, then its transitions |
| A state declared before its parent | `E0080`: state `b` is declared before its parent `a` |
| A state declared after a state that is not below its parent | `E0080`: state `d` is declared after `c`, which is not below its parent |
| An initial transition whose target is not below its state (its own state among them) | `E0080`: the initial transition of `a` does not lead below it |
| A shallow history's default that is not a direct substate, or a deep one's that is not below | `E0080`: the history of `a` has a default that is not a substate of it |
| A state with substates and no initial transition | `E0080`: state `a` has substates and no initial transition |
| `initial` or `history` in a state without substates | `E0080`: state `a` has an initial transition or a history and no substates |
| `-> a history` to a state that declares none, in a row or in a branch | `E0080`: state `c` enters the history of `a`, which declares none |
| A state no path from the machine's initial transition reaches | `E0080`: state `b` cannot be reached |
| `pass` with an action anywhere on the way from its trigger | `E0080`: state `b` leaves `A` to its parent after an action |
| `pass` as all a state does with a signal (`A pass;`, `A { [else] pass; }`) | `E0080`: state `b` leaves `A` to its parent as all it does with it |
| A name that is one of the notation's words | `E0080`: `deep` is one of the notation's words |
| A state more than 15 levels below a top state | `E0080`: state `l16` lies more than 15 levels deep |
| A choice nested more than 15 deep | `E0080`: state `a` has a choice nested more than 15 deep |
| More than 255 states | `E0080`: a machine has at most 255 states |
| More than 65,535 rows | `E0080`: a machine has at most 65,535 rows |
| Some 120 items in one state | The compiler's recursion limit; the declaring crate may raise it with `#![recursion_limit]` |

Reachability follows what a machine can do: a state is reached through
the targets of the transitions of reached states, the initial transition
of a state a transition comes to rest at, the history default of a state
entered through its history (or, for shallow history, the initial
transition of a remembered substate), and the states above all of
these. A state entered only on the way to a deeper target runs neither
its initial transition nor its history.

Each rule but the last has a fixture, a source file that breaks it, in
`crates/longshore_statechart/tests/fixtures/bin/`, beside `good.rs`,
which keeps every rule, and three that sit exactly at the limits. The
last is the compiler's own, and was measured, not fixed in a fixture: a
state of 110 internal transitions compiles, one of 125 reaches the
recursion limit. The
test `fixtures` of `chart_units` makes them a package under the target
directory, runs `cargo check` on it once, offline, and holds what the
compiler printed for each fixture to the code and the names in the table
above, and, for an error at a name, to the name's line and column:

```sh
cargo test -p longshore_statechart --test chart_units fixtures
```

## The drawing

```rust
use longshore_statechart::{draw, View};

let text: String = draw(GRAPH.rows(), &View::new());
```

`draw` gives the machine as text, by the paper's layout. The same rows
and view give the same bytes on every host; no line has trailing blanks,
and every line, the last too, ends in a line feed.

### How to read it

Take the door's drawing again:

```text
●                               ─┐
opened ══════════════════════════│═══▲
  CLOSE                         ─┤   │
shut ════════════════════════════▼═══│
│ entry / latch                      │
│ exit / unlatch                     │
│ ●                             ───┐ │
│ KNOCK / answer ─■                │ │
│ closed ══════════════════════════◆═│
│   OPEN                        ───│─┘
│   LOCK / turn bolt            ─┐ │
│ locked ════════════════════════▼═│══
│ │ UNLOCK                         │
│ │   [right key] / draw bolt   ───┘
│ │   [else] / refuse ─■
│ │ KNOCK
│ │   [at night] / stay quiet ─■
│ │   [else] ↑
```

- **Rows.** One row of the declaration a line, in the order declared.
- **Depth.** A state's items stand one depth (two columns) deeper than
  the state; a choice's branches one deeper than the choice.
- **Guides.** A state that has anything two depths or more below it (a
  substate's items, or a choice's branches) has a guide, `│` in its own
  column, on every line it contains. `shut` and `locked` have one;
  `closed` does not.
- **Rails.** A state's name is followed by its rail, `═`, out to the last
  lane. Transitions arrive on rails.
- **Lanes.** To the right of the widest row stand the lanes, two columns
  each, the innermost first. Every transition into one state shares one
  lane: a *net*. A transition's row has a line, `─`, out to its net's
  lane. Nets get lanes shortest first, nets of one length in the order of
  their first rows, each in the innermost lane that is free over its
  whole length, so one lane can serve several nets that do not overlap
  (the door's first lane holds the net into `shut`, then the one into
  `locked`).

| Glyph | Meaning |
|---|---|
| `●` | An initial transition: the machine's (unindented) or a state's |
| `H`, `H*` (as a row) | A shallow or a deep history; its line goes to its default |
| `entry / brief`, `exit / brief` | Entry and exit actions |
| `SIG, SIG / brief` | A transition and its action |
| `─■` after a label | An internal transition |
| ` ↑` after a label | `pass`: the event goes to the parent |
| A label with no line | A choice: its branches are the rows below |
| `[guard]`, `[else]` | A branch, drawn as its outcome is |
| `┐` | A line turns down into its lane |
| `┘` | A line turns up into its lane |
| `┤` | A line joins a lane that goes on both ways |
| `│` in a lane | The lane passes; a rail or another line gives way to it |
| `▼`, `▲`, `◆` | On the target's rail: the net arrives from above only, from below only, or from both |
| `H` on a rail | The net enters the state through its history |
| `…` after a state's name | The state is folded |

The toaster of the paper (`crates/longshore_statechart/tests/model/toaster.txt`)
shows a net into a history: `CLOSE -> doorClosed history` ends in `H` on
`doorClosed`'s rail.

### Views

`View` says what to show:

```rust
let whole = draw(GRAPH.rows(), &View::new());
let bare = draw(GRAPH.rows(), &View::new().briefs(false));
let top = draw(GRAPH.rows(), &View::new().level(2));
let folded = draw(GRAPH.rows(), &View::new().fold(&["locked"]));
```

- **Briefs.** `briefs(false)` drops the actions' briefs: a row is its
  label alone (`entry`, `exit`, its triggers). A guard keeps its name.
- **Folding.** `fold(&["locked"])` folds states by name: a folded state
  is marked ` …` and its rows are not shown. A transition into a state it
  hides goes to the folded state's rail; a transition whose source it
  hides is dropped. A transition into the history of a state that is
  folded but shown keeps its own net and its `H`; one whose target is
  hidden joins the folded state's net and ends in an arrow. Choices are
  never folded.
- **Levels.** `level(n)` folds every state at level `n` or deeper, the
  top states being at level 1. The door at `level(2)`:

  ```text
  ●                  ─┐
  opened ═════════════│
    CLOSE            ─┤
  shut ═══════════════▼
    entry / latch
    exit / unlatch
    ●                ─┐
    KNOCK / answer ─■ │
    closed … ═════════▼
    locked … ══════════
  ```

- **Counts.** `counts(&counts)` puts each counted row's count at the end
  of its line, and the unhandled pairs after the drawing (*Coverage*).

### Reviewing a change

The drawing is the reviewed form of a machine. Keep it in a file beside
the declaration and hold the declaration to it with a test:

```rust
use longshore_statechart::{check_drawing, View};
use std::path::Path;

#[test]
fn the_door_is_drawn_as_its_file_has_it() {
    let kept = Path::new(env!("CARGO_MANIFEST_DIR")).join("model/door.txt");
    assert_eq!(check_drawing(door::GRAPH.rows(), &View::new(), &kept), Ok(()));
}
```

`check_drawing` compares the drawing with the file. When they differ it
returns the first line that differs, as each side has it (`None` for a
line one side does not have). With the door's `[else] / refuse;` changed
to `[else];`:

```text
model/door.txt is not the drawing; its line 15 differs:
  drawn: Some("│ │   [else] ─■\n")
  kept:  Some("│ │   [else] / refuse ─■\n")
LONGSHORE_REDRAW=1 writes the drawing, to be reviewed with the declaration
```

The workflow for a change to a machine:

1. Change the declaration. The drawing's test fails.
2. Write the drawing again: `LONGSHORE_REDRAW=1 cargo test -p <crate>
   <the drawing's test>`. With the variable set to `1`, `check_drawing`
   writes the file in place of comparing it.
3. Review `git diff model/<machine>.txt` beside the declaration's diff.
   A new row is a new line; a moved transition is a line whose lane
   moved. A diff larger than the change made is worth a second look.
4. Commit the declaration and the drawing together.

`longshore_statechart`'s own tests keep their snapshots, drawings and
QModel exports alike, in `crates/longshore_statechart/tests/model/`, and
`LONGSHORE_REDRAW=1` rewrites those too.

## Coverage

With the feature `cover`, every machine counts what it did, in a
`static COVER` beside the machine. There is a counter for:

- each state: the times it was entered;
- each initial transition and history row: the times it was followed (a
  history row counts the times its default was taken);
- each transition, internal transition, `pass` and branch that ends an
  event or leaves it to the parent: the times it was taken;
- each pair of a leaf state and a signal that no state handled.

Entry and exit rows and a choice's head have no counter: what a choice
did is counted on the branch that ended it.

Without `cover`, nothing is counted and the marks compile to nothing.
`longshore_statechart::COVER_ON` says whether the feature is on. Turn it
on only in development dependencies; a bench should assert
`!COVER_ON`, since one `cargo` invocation that builds a crate's tests and
its bench together turns it on for both.

Reading the counters:

| Call | Gives |
|---|---|
| `COVER.count(tran)` | The count of one row |
| `COVER.missed(State::x as u8, sig.index(), Sig::COUNT)` | The count of one unhandled pair |
| `COVER.read(&GRAPH)` | `Counts`: the count of every row, by index, and the unhandled pairs met, each with its leaf's and its signal's name |
| `COVER.reset()` | Every counter back to zero |
| `counts.taken(tran)` | The count of one row |
| `counts.never(&GRAPH)` | The counted rows that were never taken, in model order |
| `counts.add(&other)` | The union of two runs' counts |

The counters are atomic, since a model checker steps a machine from
several threads. **There is one table for a machine type in a process**:
every machine of the type counts into it. Two tests in one binary that
dispatch the same type would mix their counts, so ordinary tests never
read counts. Counts are read by a *coverage run*, a process of its own
that runs its models one after another.

Two more things to know before trusting a count:

- **Taken means executed.** A model checker runs a step and only then
  drops a successor outside its bounds, so a branch counts even if every
  execution of it led out of bounds. That a scenario's result was seen is
  shown by the model's own properties, not by a count.
- **Counts are not stable numbers.** A checker replays steps and stops
  early once its properties are decided. Hold a run to which rows were
  never taken, not to the numbers.

### A coverage run

`Coverage` (feature `draw`) is the run:

```rust
let mut run = Coverage::new("door", &GRAPH, &COVER, dir);
let bolted = GRAPH.find("closed", "LOCK", &[]);
run.model("day", &[bolted], || { /* run the model */ });
let all = run.finish()?;
```

- `Coverage::new(machine, &GRAPH, &COVER, dir)` starts a run that writes
  into `dir`, which is build output (use `CARGO_TARGET_TMPDIR`), not
  committed.
- `.only(std::env::args().skip(1))` runs only the models named on the
  command line, all of them if none is; it passes over the options the
  test harness takes.
- `model(name, &named, || ...)` clears the counters, runs the model to its
  end (every checker thread joined), reads and clears them again, and
  writes `<machine>.<name>.cover.txt`. Each row of `named` that the model
  did not take fails the run, and so does a named row that has no
  counter: a `find` whose path stops at a choice gives the choice's
  head, which nothing counts.
- `finish()` writes the union of the models' counts to
  `<machine>.cover.txt` and returns it, or, line by line, what failed: a
  named row not taken (`` day: `closed.LOCK` was not taken ``), a file that
  could not be written, a run built without `cover`, or a run in which no
  model ran.

The files are the machine's drawing with counts. A count stands two
columns after the last lane, right-aligned in eight columns; a count of
zero is marked ` !`. After the drawing comes one line for each unhandled
pair that was met, in model order of the leaf and then by the signal's
index. The end of the door's file after a model that locked the door,
knocked, tried to open it and unlocked it:

```text
│ locked ════════════════════════▼═│══        1
│ │ UNLOCK                         │
│ │   [right key] / draw bolt   ───┘          1
│ │   [else] / refuse ─■                      0 !
│ │ KNOCK
│ │   [at night] / stay quiet ─■              0 !
│ │   [else] ↑                                1
unhandled  locked  OPEN  1
```

The simplest run is a test target of its own, so that it is a process of
its own:

```toml
[[test]]
name = "door_cover"
path = "tests/cover.rs"
harness = false
```

```rust
use longshore_statechart::Coverage;
use my_crate::door::{Machine, COVER, GRAPH};
use my_crate::{Door, Ev, Sig};
use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("model");
    let mut run = Coverage::new("door", &GRAPH, &COVER, dir).only(std::env::args().skip(1));
    let bolted = GRAPH.find("closed", "LOCK", &[]);
    run.model("day", &[bolted], || {
        let mut cx = Door { code: 7, ..Door::default() };
        let mut m = Machine::start(&mut cx);
        let _ = m.dispatch(&mut cx, &Ev { sig: Sig::LOCK, key: 0 });
    });
    match run.finish() {
        Ok(all) => {
            for tran in all.never(&GRAPH) {
                println!("never taken: {}", GRAPH.label(tran));
            }
        }
        Err(failed) => {
            eprint!("{failed}");
            std::process::exit(1);
        }
    }
}
```

`crates/longshore_statechart/tests/cover/main.rs` (`chart_cover`) is a
run of this form. Where the models live in a harnessed test binary, as
`longshore_wal`'s do, the run is a test of that binary that is not run
with the others, started by one that is (see below).

## A real use: a log's life in `longshore_wal`

A log in `longshore_wal` is free, being added, open, or held from an
opening until its user resolves it. That life is a machine,
`crates/longshore_wal/src/life.rs`. A log the table keeps, open or held,
is in `kept`, which holds what the two have in common: a truncation or
a reset (`CUT`) leaves either open, and a removal (`REMOVED`) frees the
slot of either. `kept` itself is never the leaf; its initial transition
makes a log that is added or found open.

```rust
statechart! {
    machine Life, context LogState, event Ev, signal Sig;
    initial -> free;
    state free {
        ADD -> adding / begin;
        FOUND -> kept;
    }
    state adding {
        ADDED -> kept;
    }
    state kept {
        initial -> open;
        CUT -> open / unhold;
        REMOVED -> free / forget;
    }
    state open : kept {
        HELD -> held;
    }
    state held : kept {
        REPAIRED -> open / whole;
    }
}
```

Its context is the log's own state, `LogState`, which keeps the machine
in a field as an `Option` and copies it out to dispatch:

```rust
pub(crate) fn life(&mut self, ev: Ev) -> bool {
    let Some(mut life) = self.life else {
        return false;
    };
    let taken = life.dispatch(self, &ev).is_some();
    self.life = Some(life);
    taken
}
```

What the rest of the crate reads of a log's life is a view of
`life.leaf()`, `LogState::slot()`, which gives the four states the
crate's contract names. Nothing else writes the state. While an event
runs, the machine is out of its field, so an action that read the state
would see the one before the event; no action does.

Its drawing, `crates/longshore_wal/model/log.txt`, held by the unit test
`life::a_logs_life_is_drawn_as_its_file_has_it`:

```text
●                    ─────┐
free ═════════════════════◆
  ADD / begin        ─┐   │
  FOUND              ─│─┐ │
adding ═══════════════▼═│═│
  ADDED              ───┤ │
kept ═══════════════════▼═│
│ ●                  ───┐ │
│ CUT / unhold       ───┤ │
│ REMOVED / forget   ───│─┘
│ open ═════════════════◆══
│   HELD             ─┐ │
│ held ═══════════════▼═│══
│   REPAIRED / whole ───┘
```

Its coverage run, `crates/longshore_wal/tests/model/cover.rs`, takes
each of the log's nine campaigns as a model, at its seeds (40 unless
`WAL_MODEL_SEEDS` says otherwise), and one model more. Each campaign
must take a log added, removed and cut (`free.ADD`, `adding.ADDED`,
`kept.CUT`, `kept.REMOVED`) and a log found again (`free.FOUND`); `Power`, `Bits`, `Silent`, `Opening` and `Sectors`,
whose faults hold a log, must also find one held (`open.HELD`). No
campaign repairs a log, so none takes `held.REPAIRED`: the graph showed
that row, and no hand-written list of cases had it (the explorations'
case `repaired` is any repair reported, of which a partial one leaves
the log held). The model `repairs` takes it: a log that lost one of its
five entries on the medium is found held and given the entry again, for
each of ops 2 to 5, and the repair makes it whole. After the run, the
rows no model took must be none, and the signals no state took must be
none: each signal is sent where the set has done what it names, so one
the machine does not take is a state the set did not expect.

`wal_model`'s tests run side by side in one process, which shares one
table of counts. So the run, `cover::the_coverage_run`, is `#[ignore]`d,
and the ordinary test `cover::the_campaigns_take_every_row_of_a_logs_life`
starts the test binary again with that one test alone, which makes it a
process of its own:

```sh
cargo test -p longshore_wal --test wal_model cover::
```

It writes a file for each model, `log.clean.cover.txt` to
`log.sectors.cover.txt` and `log.repairs.cover.txt`, and their union
`log.cover.txt`, under `target/tmp/model/`; the run takes some six
seconds.

## The QModel export

```rust
use longshore_statechart::to_qmodel;

let xml: String = to_qmodel("Door", GRAPH.rows())?;
```

`to_qmodel` writes the machine as a QModel file (`qmodel-1`), the text
format of the notation's reference implementation
(<https://github.com/QuantumLeaps/ai-statechart>), laid out as that
project's `models/` files are, so the machine can be opened in its
interactive view. The machine is a class of the name given. Guards and
actions are their briefs, in comments; there is no code. The format's
schema allows only QP's frameworks, so the file names `qpc`, which is not
true of the machine, and says so in its `doc` element. The file is for
drawing, not for generating code.

What maps directly: states and their superstates, entry and exit
actions, initial transitions, shallow and deep history, transitions,
internal transitions, history targets (`via="history"`), and choices
with guards and `else`.

What does not, since the format has no `pass` and no choice of `[else]`
alone:

| In the declaration | In the export |
|---|---|
| A choice of `[else]` alone | Its `[else]`'s outcome, the two actions in one block |
| A choice every outcome of which is `pass` | A `pass`: the transition is left out |
| `[else] pass;` | Left out: a choice without `else` leaves the event to the superstate there |
| `[guard] pass;` | A branch with no target, whose action says `// pass: left to the superstate` |
| A state with no row | One element, closed where it opens |

A name the format does not take (letters of ASCII, digits and `_`, not a
digit first) is refused: `to_qmodel` returns the first such name, of the
machine, a state or a signal. A raw identifier is written without its
`r#`. A signal named `CATCH_ALL`, plain or as `r#CATCH_ALL`, is refused
too: the reference implementation reads that name as its catch-all
trigger, which means something else.

**How the export was checked.** By script, not in the editor. The
exports of the paper's three machines, the toaster, PELICAN and
`qhsmtst` (`crates/longshore_statechart/tests/charts/`, transcribed from
the reference implementation's `models/`), are kept as snapshots in
`tests/model/*.qmodel`. They validate against the reference
implementation's schema, `qmodel-1.xsd`, with `xmllint` (by hand; the
schema is not kept in this repository). With every block's text and the
documentation elements taken out, each is the model it was transcribed
from, element for element and attribute for attribute, but for one
place: in the toaster, the action of the machine's initial transition,
C's `(void)par;`, was not transcribed, so the export's initial
transition has no action there. No export has been opened in the
reference implementation's editor.

## Performance

Dispatch through `statechart!` was measured against the same machine
written by hand in the same shape and against one flattened by leaf
(`QHsmTst`, 4,096 events, medians of five runs, Apple M3 Max): 7.4 ns an
event declared, 11.0 ns by hand, 4.1 ns flattened. The declared machine
is a third faster than the hand-written one of its shape, for a reason
not found: the two walk the parents by the same steps, and the
hand-written one given a table of parents in place of its `match` is no
faster. So "not slower than the hand-written machine" is weaker evidence
than it looks; the flattened `match`, 1.8 times faster than the declared
machine, is the honest floor. Compiling a declaration of 40 states and
377 rows takes 1.37 s (`cargo build`); 120 states take 9.23 s.
[`bench/results/statechart-dispatch.md`](../bench/results/statechart-dispatch.md)
has the method and every number.

## What is not supported

- **Orthogonal regions.** The notation has none. Concerns that would be
  regions nest as products of states (`primary_fast`,
  `primary_guarded`).
- **Deferred events**, and dispatch from inside an action: one event runs
  to completion, and an action cannot dispatch, since the context is
  borrowed.
- **Guards that change the context**: a guard takes `&self`.
- **The event in entry, exit and initial actions**: they take none, since
  no event is in hand when a machine starts.
- **An interactive viewer.** The QModel export opens in the reference
  implementation for that.
- **Generating Rust from QModel files**, or the declaration rewritten
  from its graph: the drawing is the reviewed form.
- **Counts per machine.** Counters are per machine type, per process.
- **Beyond the limits**: 255 states, 65,535 rows, 15 levels below a top
  state, choices 15 deep, and some 120 items in one state without raising
  the recursion limit.
