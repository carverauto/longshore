## ADDED Requirements

### Requirement: A statechart declared in Rust
The crate `longshore_statechart` SHALL provide `statechart!`, a declaration
in which each line states one fact: states, each naming its parent; entry
and exit actions; initial transitions; shallow and deep history;
transitions with one or more triggers, an optional target and an optional
action; internal transitions; and nested choices whose branches are
evaluated in order and end in `else`. Guards and actions SHALL be methods
of a context type, named in the declaration. The declaration SHALL be the
only source of the machine's dispatch, drawing and coverage map. The crate
SHALL have no dependency and SHALL be `publish = false` until a published
crate needs it.

#### Scenario: A machine declared
- **WHEN** the paper's toaster is declared with `statechart!`
- **THEN** it compiles to a machine whose states, transitions and branches are those the paper draws

#### Scenario: Moving a state
- **WHEN** a state is moved under another parent
- **THEN** one word of the declaration changes

### Requirement: Checked at compile time
A declaration SHALL fail to compile, pointing at its line or naming its
state, when it names an unknown state, guard or action; handles a signal
twice in one state; has a cycle among parents; has an initial transition
to a state that is not a substate, or a composite without one; has a
choice that does not end in `else`; or has a state no transition, initial
transition or history enters. Each check SHALL have a test that expects
its error by code.

#### Scenario: An unknown target
- **WHEN** a transition names a state the declaration does not declare
- **THEN** compilation fails at that transition's line

#### Scenario: A signal handled twice
- **WHEN** a state handles the same signal in two transitions
- **THEN** compilation fails at the second

#### Scenario: A choice without else
- **WHEN** a choice's branches end without `[else]`
- **THEN** compilation fails at the choice

### Requirement: Dispatch with statechart semantics
The machine SHALL run one event to completion: the signal is looked up in
the current leaf and then in each parent, and ignored if none handles it;
guards are evaluated in order and `else` takes the rest; a
transition exits from the current leaf up to, not including, the least
common ancestor of its source and target, running exit actions outward,
then enters down to its target and follows initial transitions or history
to a leaf; a self-transition exits and enters its source; an internal
transition changes no state. Dispatch SHALL use static `match`es, allocate
nothing, and return the identity of the transition or branch taken. The
machine's state SHALL be a small `Copy`, `Hash`, `Eq` value.

#### Scenario: Exit and entry order
- **WHEN** a transition is taken from a state nested three deep to a sibling of its grandparent
- **THEN** the exit actions run from the innermost outward, then the target's entry action, then its initial chain's

#### Scenario: Against an interpreter
- **WHEN** random machines dispatch random signals through the generated code and through an interpreter of their graphs
- **THEN** both take the same transitions and run the same actions in the same order

#### Scenario: As fast as hand-written
- **WHEN** a machine dispatches through `statechart!` and through a hand-written `match` of the same machine, five runs each
- **THEN** each median lies within the other's range

### Requirement: Coverage outside the machine's state
Every transition and branch SHALL be counted when taken, and every signal
no state handled by the leaf it arrived in, in a table outside the
machine's state, readable and resettable through the graph, safe across
threads. Counting SHALL be compiled only with the crate's `cover` feature,
which users turn on for their tests, and SHALL cost no instruction
otherwise.

#### Scenario: Counted in a checked build
- **WHEN** a machine dispatches in a build with the `cover` feature
- **THEN** the table counts each transition taken, and each signal ignored by the leaf it arrived in

#### Scenario: Nothing in production
- **WHEN** a machine is built without the `cover` feature
- **THEN** its dispatch is the same code as without marks

### Requirement: The drawing as text
The graph SHALL draw itself as text in the Linear Statechart Notation by
the paper's procedure: rows in model order, depth as indentation with
nesting guides, transitions grouped into nets by target and assigned to
lanes shortest range first, junction dots, arrowheads, history markers,
internal stubs, choice spines, and gaps where lanes cross rails; with
folding, levels, and a run's counts on each row. The same graph and view
SHALL give the same bytes on every host. Tests SHALL compare each
machine's drawing with a file and rewrite it on request.

#### Scenario: The paper's lane counts
- **WHEN** the paper's toaster, PELICAN crossing and `qhsmtst` models are drawn unfolded
- **THEN** each uses five lanes, as the paper states

#### Scenario: A change reviewed as a diff
- **WHEN** a transition is added to a machine and its drawing is rewritten
- **THEN** the drawing's file differs in the rows of that transition and its lane, and nowhere else the layout does not force

#### Scenario: Coverage drawn
- **WHEN** a machine is drawn with a run's counts
- **THEN** each row shows its count, and the rows never taken are marked

### Requirement: Canonical text and the export
The graph SHALL give its declaration's canonical text, and a check SHALL
fail when a declaration in a source file is not canonical and rewrite it on
request. The graph SHALL give a canonical QModel file with guards and
actions as briefs, for the reference implementation's interactive view.

#### Scenario: Not canonical
- **WHEN** a declaration's columns are misaligned
- **THEN** the source check fails, and on request rewrites it canonical

#### Scenario: Opened in the reference implementation
- **WHEN** the QModel export of the toaster is opened in the reference implementation
- **THEN** it is drawn with the same rows as the text drawing
