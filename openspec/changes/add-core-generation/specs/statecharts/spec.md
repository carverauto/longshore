## ADDED Requirements

### Requirement: A core written in Lean
`longshore_statechart` SHALL provide, in the Lake package
`LongshoreStatechart` in the crate's directory, `Core`, a language embedded
in Lean for an algorithm's or a protocol's core: domains, `bool`, records,
fixed arrays, enumerations whose variants carry fields, tokens and a
bounded outbox; expressions with Rust's meaning for every operator,
including truncating `/` and `%` on signed values; `let`, assignment to the
state's fields and array elements, `for` over the values of a domain,
`emit` into the outbox, and calls without recursion. `Core.check` SHALL
type a program, decidably, and `Core.eval` SHALL give every program that
checks its meaning as a total Lean function; a core's theorems SHALL be
proved about `Core.eval`, directly or through a function proved equal to
it. A chart SHALL be expressible in `Core` with every construct of the
notation, its guards and actions `Core` functions, and its rules a
decidable predicate. The package SHALL depend on nothing but Lean's core
library, on a pinned toolchain, and SHALL be left out of the crate's Cargo
package.

#### Scenario: A core proved
- **WHEN** a core is written in `Core` and an invariant of every run of it is proved about `Core.eval`
- **THEN** `lake build` checks the proof, and the theorem depends on no axiom beyond Lean's standard ones

#### Scenario: A program that does not type
- **WHEN** a `Core` function assigns a record to a field of an enumeration's type
- **THEN** `Core.check` refuses it, naming the function and the field, and nothing is generated

### Requirement: Domains, tokens and records
Every domain SHALL be declared with a lower bound, an upper bound and a
predicate in `Core`'s predicate language (comparisons between its
variables and with constants, `%` by a constant, `&&`, `||`, `!`); a domain
without both bounds, or whose bounds no Rust integer type holds, SHALL be
refused. A domain SHALL be generated as a newtype of the narrowest Rust
integer type that holds its bounds, with a private field and one
constructor returning `None` outside the domain. A domain bounded by
another value SHALL be a token whose only constructor is a method of that
value's type, carrying that value's identity, which the methods taking it
SHALL check, and lying within a fixed outer domain. Fields in a relation
SHALL form a record whose constructor checks the relation and whose every
assignment in `Core` is proved to keep it. Each generated constructor SHALL
be held to its Lean meaning over every value of a representation of up to
16 bits, and above that over its edges and 10,000 values drawn from a
recorded seed.

#### Scenario: A domain and its newtype
- **WHEN** a group's size is declared as `1 ≤ n ≤ 7` with `n % 2 = 1`
- **THEN** a `u8` newtype is generated whose constructor accepts exactly 1, 3, 5 and 7, which a check over all 256 values confirms

#### Scenario: An unbounded domain
- **WHEN** a domain is declared with no upper bound
- **THEN** it is refused, naming the domain and the missing bound

#### Scenario: A token of another owner
- **WHEN** a token minted by one configuration is passed to a method of another
- **THEN** the method refuses it

### Requirement: Obligations discharged before generation
The emitter SHALL print a core only when Lean has proved, for every
function, over every input of its domains and every state its records
admit: that every intermediate value lies within the representation
printed for it; that every index lies within its array; that every divisor
and modulus is not zero; that every shift is narrower than its operand;
that every value assigned to a domain or a record lies in it; that the
outputs one step can emit fit the outbox; and that every `match` is
exhaustive. A core with an obligation unproved SHALL NOT be generated, and
the emitter SHALL name the obligation and the function.

#### Scenario: An overflow not ruled out
- **WHEN** a function adds two values whose domains allow a sum beyond the representation printed for it
- **THEN** the obligation that the sum fits cannot be proved, and the emitter refuses the core, naming the function and the obligation

#### Scenario: Proved for every input
- **WHEN** the rotation `(v + g) % n` is written over a view, a group number and a group size whose domains bound the sum and exclude `n = 0`
- **THEN** its obligations are discharged from the domains, and the generated function needs no check at run time

### Requirement: A whole core generated as safe Rust
`lake exe emit` SHALL generate a core as one Rust module: its domains,
tokens, records and enumerations, its functions, its state with the
dispatch as a flat `match` on leaf and signal, its graph and coverage
marks, its trace codec and its exploration. The dispatch SHALL be the
library's flattening of the chart, proved in Lean equal to the notation's
hierarchical semantics for every chart that keeps the notation's rules.
The module SHALL forbid `unsafe`, allocate nothing, contain no `panic!`,
`unwrap`, `expect` or `unreachable!`, pass the workspace's clippy lints,
be the same bytes on every host for the same core, and name on every item
the `Core` definition and the reference section it came from. It SHALL be
committed, held to the emitter's output on every pull request and
rewritten on request; a crate using it SHALL build and run its ordinary
tests without Lean. No Lean definition SHALL be generated from Rust. The
emitter SHALL also write the table from each reference section to its
`Core` definitions, generated items and theorems.

#### Scenario: A stale core
- **WHEN** a `Core` function is changed and the generated module is not written again
- **THEN** the check fails, naming the module, and `LONGSHORE_REDRAW=1` writes it

#### Scenario: Safe and without failure paths
- **WHEN** the generated module of a core is compiled
- **THEN** it compiles under `#![forbid(unsafe_code)]`, and contains no allocation and no panicking construct

#### Scenario: Traced to the reference
- **WHEN** a reviewer looks up a section of the core's reference
- **THEN** the traceability table names the `Core` definitions implementing it, their generated items, and the theorems proving its claims

### Requirement: Explicit bounds and a generated exploration
A core SHALL declare in Lean the bounds it is explored within: its initial
states and, for each field of its events, a finite range inside its
domain. The emitter SHALL generate a stateright model of the generated core
over those bounds, offering every event they allow from every state, with
the core's invariants, written as `Core` predicates and proved in Lean, as
`always` properties and its scenarios as `sometimes` properties.

#### Scenario: The bounds named
- **WHEN** a core is explored
- **THEN** the bounds it was explored within are those declared beside its model, and its receipt states them

### Requirement: A receipt for every core
Every generated core SHALL have a receipt, written by the emitter and the
replay: the core and its reference; each theorem and the axioms it depends
on; the obligations proved; the generator's version and the Lean
toolchain; the bounds explored, the states, the steps offered and
replayed, the outcomes covered and the mismatches; the Rust toolchain; and,
for each claim, whether it is proved, holds by construction, or was
explored within the bounds.

#### Scenario: A receipt read
- **WHEN** a core's back-to-back run passes
- **THEN** its receipt lists its theorems with only Lean's standard axioms, every obligation proved, as many steps replayed as offered, every outcome covered and no mismatch

### Requirement: Generated cores as fast as hand-written ones
A generated core's step SHALL be no slower, at the median of five runs,
than the same core written by hand in the same shape, measured first on
the spike's machine and recorded in `bench/results/`.

#### Scenario: Measured against hand-written
- **WHEN** the spike's machine is generated and its step benchmarked against its hand-written form
- **THEN** the generated step's median is no greater than the hand-written one's

### Requirement: The dispatch of hand-written machines held to the Lean semantics
The crate SHALL hold the dispatch `statechart!` generates for machines
declared in Rust to the Lean semantics. Its test machines that together use
every construct of the notation SHALL be written in `Core` and their
declarations emitted for the macro; random walks of each, dispatched with
a context that answers guards at random and records the guards asked and
the actions run, SHALL be replayed by the Lean semantics, which SHALL ask
the same guards in the same order, run the same actions, give the same
labels and reach the same leaf and history memory, which a machine SHALL
give read-only.

#### Scenario: The same steps in both
- **WHEN** the walks of the test machines are replayed by the Lean semantics
- **THEN** no step differs, and an outcome of every construct was taken

#### Scenario: A semantic difference
- **WHEN** the macro's dispatch is changed to run an entry action before the transition's action
- **THEN** the replay fails at the first step that takes such a transition, naming it and the actions each side ran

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
