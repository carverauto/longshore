## ADDED Requirements

### Requirement: A chart written in Lean
`longshore_statechart` SHALL provide, in the Lake package
`LongshoreStatechart` in the crate's directory, a chart as Lean data with
every construct `statechart!` takes (states with parents, entry and exit
actions, initial transitions with actions, shallow and deep history,
transitions with one or more triggers, targets entered directly or
through history, internal transitions, `pass`, nested choices after an
optional action), over the user's own finite types of states, signals,
guards and actions; the notation's compile-time rules as one decidable
predicate; and the notation's semantics as a function: from a
configuration (the leaf and each history's memory), a context and a
signal, the configuration and context after, the outcome's label as
`GRAPH.label` prints it, and the actions run, in order. Labels SHALL
identify a chart's outcomes (transitions, internal transitions and
branches) uniquely, and a theorem SHALL state it for every chart that
keeps the rules. The package SHALL depend on nothing but Lean's
core library, on a pinned toolchain.

#### Scenario: A chart proved
- **WHEN** a chart is written in Lean and a property of every run of its model is proved
- **THEN** `lake build` checks the proof, and the theorem depends on no axiom beyond Lean's standard ones

#### Scenario: The rules decided
- **WHEN** a chart written in Lean names a signal twice in one state
- **THEN** `decide` shows it does not keep the rules, and the emitter refuses to print it, naming the state and the signal

### Requirement: The declaration generated from a Lean chart
For a chart written in Lean, a Lean program (`lake exe emit`) SHALL print
its `signals!` and `statechart!` declarations, marked as generated and
naming their source, the same bytes on every host, with states and
signals numbered as the Lean chart orders them. The printed file SHALL be
committed and SHALL be the only source of the machine's structure in Rust;
a check run on every pull request SHALL fail when it differs from what the
emitter prints, and SHALL rewrite it on request. No Lean chart SHALL be
generated from Rust. Building the crate that uses the declaration, and its
ordinary tests, SHALL need no Lean. Charts declared directly in Rust SHALL
keep working unchanged.

#### Scenario: A stale declaration
- **WHEN** a transition is added to a Lean chart and the generated declaration is not written again
- **THEN** the check fails, naming the file, and `LONGSHORE_REDRAW=1` writes it

#### Scenario: Built without Lean
- **WHEN** a crate whose machine is generated from Lean is built and tested on a host without Lean
- **THEN** it builds and its ordinary tests pass

### Requirement: The dispatch held to the Lean semantics
The crate SHALL hold the dispatch `statechart!` generates to the Lean
semantics. Its test machines that together use every construct of the
notation SHALL be written in Lean and their declarations generated. Random
walks of each SHALL be dispatched in Rust with a context that answers
guards at random and records the guards asked and the actions run, and
SHALL be replayed by the Lean semantics answering guards from the record:
for every step it SHALL ask the same guards in the same order, run the same
actions in the same order, give the same label and reach the same leaf and
history memory. A machine SHALL give its history memory, read-only, for
this.

#### Scenario: The same steps in both
- **WHEN** the walks of the test machines are replayed by the Lean semantics
- **THEN** no step differs, and every row of every test machine was taken

#### Scenario: A semantic difference
- **WHEN** the Rust dispatch is changed to run an entry action before the transition's action
- **THEN** the replay fails at the first step that takes such a transition, naming the step and the actions each side ran

### Requirement: Domains generated from Lean
A value's domain SHALL be declared in Lean with a lower bound, an upper
bound and a predicate written in the crate's predicate language
(comparisons between its variables and with constants, `%` by a constant,
`&&`, `||`, `!`), whose meaning in Lean is the one the proofs use; a domain
without both bounds, or whose bounds no Rust integer type holds, SHALL be
refused. The emitter SHALL generate each domain as a Rust newtype of the
narrowest integer type that holds its bounds, with a private field and a
single constructor returning `None` for a value outside the bounds or the
predicate. A domain bounded by another value's field SHALL be a token
whose only constructor is a method of that value's type, carrying that
value's identity, which the methods taking the token SHALL check; such a
domain SHALL lie within a fixed outer domain. Two fields in a relation
SHALL be a record whose constructor checks the relation. Each generated
check SHALL be held to its Lean meaning over every value of a
representation of up to 16 bits, and above that over its edges and values
drawn from a recorded seed.

#### Scenario: A domain and its newtype
- **WHEN** a group's size is declared in Lean as `1 ≤ n ≤ 7` with `n % 2 = 1`
- **THEN** the emitter generates a `u8` newtype whose constructor accepts exactly 1, 3, 5 and 7, which a check over all 256 values confirms

#### Scenario: An unbounded domain
- **WHEN** a domain is declared in Lean with no upper bound
- **THEN** the emitter refuses it, naming the domain and the missing bound

#### Scenario: A token of another owner
- **WHEN** a token minted by one configuration is passed to a method of another
- **THEN** the method refuses it

### Requirement: Functions generated from Lean
The emitter SHALL generate a function between domains written in Lean in
the crate's expression language (its arguments and constants, `+`, `-`,
`*`, `/`, `%`, `min`, `max`, comparisons, `if`, explicit widening casts
and the fields of records, each operator with Rust's meaning) as Rust
only with proofs, over every input of its domains, that its result lies
in its output domain and that every intermediate value lies within the
Rust representation printed for it; it SHALL then hold for every input of
its domains, with no bound of exploration. A function whose result can
leave its output domain SHALL return `Option` in Lean and in Rust, its
theorem stating when it is `some`. A conversion between domains SHALL be
generated as `From` only when Lean proves the source domain within the
target, and as `TryFrom` otherwise. Each generated function SHALL be held
to its Lean meaning as the generated checks are.

#### Scenario: A rotation proved for every input
- **WHEN** `(v + g) mod n` is written in the expression language over a view, a group number and a group size
- **THEN** it is generated only once Lean proves the result below `n` and the sum within its representation, and it then needs no runtime check

#### Scenario: A function that can miss its domain
- **WHEN** a function's result lies in its output domain for some inputs only
- **THEN** it is generated returning `Option`, and a theorem states the inputs for which it is `some`

## MODIFIED Requirements

### Requirement: Coverage outside the machine's state
A table beside the machine and outside its state SHALL count every state
entered, every initial transition and history followed, every
transition, internal transition and branch taken, and every signal no
state handled by the leaf it arrived in, safe across threads, with a
call to read it and one to reset it. Its counters SHALL be kept in
shards, one a thread up to a fixed number, each on cache lines of its
own, summed when read and cleared when reset, exact and allocating
nothing, so that threads counting at once do not contend. Counting SHALL be
compiled only with the crate's `cover` feature, which users turn on for
their tests, and SHALL cost no instruction otherwise, nor in explored
builds (`--cfg longshore_explore`); the crate SHALL say whether it is on.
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

#### Scenario: Many threads counting
- **WHEN** eight threads dispatch one machine type with the `cover` feature
- **THEN** a dispatch costs at most twice what it costs on one thread, and the counts read are the exact sum of every thread's

#### Scenario: Nothing counted in an exploration
- **WHEN** a machine is built with the `cover` feature under `--cfg longshore_explore`
- **THEN** its dispatch counts nothing
