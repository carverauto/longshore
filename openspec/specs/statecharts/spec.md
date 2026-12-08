# statecharts Specification

## Purpose
TBD - created by archiving change add-statechart. Update Purpose after archive.
## Requirements
### Requirement: A statechart declared in Rust
The crate `longshore_statechart` SHALL provide `statechart!`, a declaration
in which each line states one fact: states, each naming its parent and
declared in the order of the drawing's rows; entry and exit actions;
initial transitions; shallow and deep history; transitions with one or
more triggers, an optional target and an optional action; internal
transitions, with an action or none; an event left to the parent; and
nested choices, optionally after an action, whose branches are evaluated
in order and end in `else`. Guards and actions SHALL be methods of a
concrete context type named in the declaration, guards unable to change
it; signals and events SHALL be the user's types through two small
traits. The declaration SHALL be the only source of the machine's
dispatch, drawing and coverage map. The crate SHALL have no dependency
and SHALL be `publish = false` until a published crate needs it.

#### Scenario: A machine declared
- **WHEN** the paper's toaster is declared with `statechart!`
- **THEN** it compiles to a machine whose states, transitions and branches are those the paper draws

#### Scenario: Used from another crate
- **WHEN** a chart is declared in a public module of a crate under the workspace's lints
- **THEN** it compiles without a warning, every item it declares documented

### Requirement: Checked at compile time
A declaration SHALL fail to compile, at the name or naming its state,
when it: names an unknown state, signal, guard or action, or one with
the wrong signature; declares a state twice, before its parent or out of
the outline's order; names a signal twice in one state; has two guards
of one name in a choice, or a choice that does not end in `else`; has
two entry, exit, initial or history items in a state; has an initial
transition or a history default whose target is not below its state, a
state with substates and no initial transition, or either item in a state
without substates; enters a state's history that it does not declare;
has a state not reachable from the top initial transition, where a state
entered only on the way to a target runs neither its initial transition
nor its history; uses one of the notation's words as a name; or exceeds
the stated limits. Each check SHALL have a fixture that the tests
compile, expecting the error code or message and the names it gives.

#### Scenario: An unknown target
- **WHEN** a transition names a state the declaration does not declare
- **THEN** compilation fails at that name

#### Scenario: A signal handled twice
- **WHEN** a state names the same signal in two transitions, in a crate other than the macro's
- **THEN** compilation fails, naming the state and the signal

#### Scenario: A choice without else
- **WHEN** a choice's branches end without `[else]`
- **THEN** compilation fails, saying that a choice ends in `[else]`

#### Scenario: A guard that would change the context
- **WHEN** a guard is a method that takes the context mutably
- **THEN** compilation fails

### Requirement: Dispatch with statechart semantics
The machine SHALL be made by starting it, and SHALL run one event to
completion: the signal is looked up in the current leaf and then in each
parent; the first state that names it handles it, its guards evaluated
in order and `else` taking the rest, unless the outcome leaves the event
to the parent; a signal no state handles is ignored. A transition SHALL
exit states from the current leaf outward, run its action, and enter
states down to its target, in that order: a state is exited only if it
does not contain the target, but for a transition to its own source,
which exits and enters it; a target above the source is neither exited
nor entered. From the target the machine SHALL follow initial
transitions, or the target's history when the transition asks for it, to
a leaf. A state with history SHALL remember the substate last entered,
shallow or deep, and take its default while it has entered none. An
internal transition SHALL change no state. Dispatch SHALL use static
`match`es, allocate nothing, and return the identity of the outcome
taken, which is its row's index in the graph. The machine's state SHALL
be a small `Copy`, `Hash`, `Eq` value that holds nothing a search would
count twice.

#### Scenario: Exit, action and entry order
- **WHEN** a transition with an action is taken from a state nested three deep to a sibling of its grandparent
- **THEN** the exit actions run from the innermost outward, then the transition's action, then the target's entry action, then its initial chain's

#### Scenario: A target above and below the source
- **WHEN** a state handles one signal with its parent as target and its parent handles another with that state as target
- **THEN** the parent is neither exited nor entered by either

#### Scenario: History
- **WHEN** a state with history is entered through it before any substate was entered, after it was left from a substate, and while a substate is active
- **THEN** it takes its default the first time, and the remembered substate after

#### Scenario: Left to the parent
- **WHEN** a state's choice ends in an outcome that leaves the event to the parent
- **THEN** the parent's handler for the signal runs, as if the state had not named it

#### Scenario: Against an interpreter
- **WHEN** the machines declared for the tests dispatch random signals, with random guard outcomes, through the generated code and through an interpreter of their graphs
- **THEN** both take the same outcomes and run the same actions in the same order

#### Scenario: As fast as hand-written
- **WHEN** a machine dispatches through `statechart!` and through the same machine written by hand in the same shape, five runs each
- **THEN** the median of the declared machine is no greater than that of the one written by hand

### Requirement: Coverage outside the machine's state
A table beside the machine and outside its state SHALL count every state
entered, every initial transition and history followed, every
transition, internal transition and branch taken, and every signal no
state handled by the leaf it arrived in, safe across threads, with a
call to read it and one to reset it. Counting SHALL be compiled only with the
crate's `cover` feature, which users turn on for their tests, and SHALL
cost no instruction otherwise; the crate SHALL say whether it is on.
Counts SHALL be read only by coverage runs, processes of their own that
run their models one after another, since the table is one a machine
type in a process: a test target of its own, or, where the models are
written for a harnessed test binary, a test of it not run with the others
that another test runs the binary again to run alone.

#### Scenario: Counted in a checked build
- **WHEN** a machine dispatches in a build with the `cover` feature
- **THEN** the table counts each state entered and each outcome taken, and each signal ignored by the leaf it arrived in

#### Scenario: Nothing in production
- **WHEN** a machine is built without the `cover` feature
- **THEN** its dispatch's code has no reference to the counters, and the bench refuses to measure with the feature on

### Requirement: The drawing as text
The crate SHALL draw a graph as text in the Linear Statechart Notation by
the paper's procedure: rows in model order, depth as indentation with
nesting guides, transitions grouped into nets by target and assigned to
lanes shortest range first, nets of one length by their first rows, with
a glyph where a line joins a lane, where a lane arrives at its target's
rail, for history and for an internal transition, and lanes drawn over
the rails and lines they cross; with folded states, levels, and a run's
counts on the rows that have counters. The same graph and view SHALL give
the same bytes on every host. Tests SHALL compare each machine's drawing
with a file and rewrite it on request.

#### Scenario: The paper's lane count
- **WHEN** the paper's toaster is drawn unfolded
- **THEN** it uses five lanes, as the paper states

#### Scenario: A change reviewed as a diff
- **WHEN** a transition is added to a machine and its drawing is rewritten
- **THEN** the drawing's file differs in the rows of that transition and its lane, and nowhere else the layout does not force

#### Scenario: Coverage drawn
- **WHEN** a machine is drawn with a run's counts
- **THEN** each row that has a counter shows its count, the rows never taken are marked, and the signals each leaf ignored are listed

### Requirement: The export
The crate SHALL give a graph as a QModel file, laid out as the reference
implementation's own, with guards and actions as briefs, for that
implementation's interactive view. The export SHALL be checked by
script, not in the reference implementation's editor: it validates
against the reference implementation's schema, and without its blocks'
texts and its documentation it is, element for element, the model a
machine was transcribed from.

#### Scenario: The paper's machines exported
- **WHEN** the toaster, PELICAN and `qhsmtst`, transcribed from the reference implementation's models, are exported
- **THEN** each export validates against `qmodel-1.xsd`, and without block texts and documentation is the model it came from, element for element and attribute for attribute

