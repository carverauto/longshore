## Context
`longshore_statechart` (archived `add-statechart`, contract S0 to S6) turns
one `statechart!` declaration into a machine's dispatch, its graph, its
coverage counters and its drawing. Machines declared with it are explored
by stateright and longshore's explorer within bounds. The spike
`bench/spikes/lean-refinement/` (2026-12-09) built a working link from a
chart proved in Lean to a Rust machine dispatching it, on a flat chart of
two states:

- the chart and the model written in Lean, the theorems proved for every
  run (only Lean's standard axioms);
- the Rust declaration generated from the Lean chart by a Lean program;
- every step stateright explored written to a trace and judged by the
  compiled Lean model: 136,124 steps, no mismatch, 167 ms to explore and
  427 ms to replay; a deliberate bug gave 1,712 mismatches, the first at
  the step where it shows;
- a first version passed while exploring 2,071 of the 136,124 steps,
  because stateright stops once each `sometimes` property has an example
  and there was no `always` one.

This change makes the link part of the crate, for every construct of the
notation and any machine of the workspace. `add-vsr` is its first user.

## Goals / Non-Goals
- Goals: a chart written once, in Lean, as the source of a machine's
  structure; every value's domain bounded below and above and generated
  from Lean as a Rust type; small functions between domains generated
  from Lean with their proofs, so they hold for every input; its semantics in Lean, held to the macro's dispatch; the
  Rust declaration generated from it; a generic, exhaustive-by-count
  replay of Rust steps against a Lean model; counting that costs nothing
  in explorations and scales across threads elsewhere; Rust builds and
  ordinary tests that never need Lean.
- Non-Goals: proving hand-written Rust code for every input (its link is
  proved by exhaustion within the explored bounds, P4); generating Rust
  beyond declarations, domains and the expression language of P7;
  translating Rust to Lean; proofs of liveness; a Lean library of the
  protocols themselves (each user writes its own model); Mathlib;
  replaying in process.

## What is proved, what is checked, what is trusted

| Claim | How it is held | Strength |
|---|---|---|
| A model's theorems hold for every run | Lean proofs over the Lean chart and the model's definitions, checked by Lean's kernel; `#print axioms` lists only `propext`, `Quot.sound`, `Classical.choice` | Proved, no bound |
| The chart's own rules (a user's, such as "no vote from `recovering`") | Theorems over the Lean chart's rows, by `decide` | Proved |
| The Rust dispatch runs the Lean chart | The declaration is generated from it; a check holds the committed file to the emitter's output | By construction, checked on every pull request |
| `statechart!` runs a chart as the Lean semantics does | Random walks of test machines covering every construct, replayed by the Lean interpreter (P3) | Checked, bounded by the walks |
| Every value lies in its domain | Domains generated from Lean as Rust types whose only constructor checks the domain's predicate (P6); the printed check held to the Lean predicate over every value of a representation up to 16 bits, and over edges and samples above | Proved in Lean; in Rust by construction, the printer checked |
| A function generated from Lean maps its input domain into its output domain, for every input | Lean proves the output lands and every intermediate value fits the Rust representation; the emitter prints only functions with those proofs (P7) | Proved for every input in the domain, given the printer (checked as above) and `rustc` |
| The hand-written Rust guards' and actions' code does what the model's definitions do | Every explored step replayed against the model (P4), every row of the chart covered; steps from generated states biased to the domains' edges | Proved by exhaustion for every step within the explored bounds, given the trusted base; not beyond them. For code that only copies, compares and checks values (P4), the bounds stand for all values |
| The abstraction from Rust state to model state is faithful | Reviewed; a deliberate bug for each abstract field must be caught by the replay | Trusted, tested |
| The compiled replay computes what the kernel-checked definitions say | Lean's compiler; the same definitions, not a copy | Trusted |
| The environment a model assumes (a bus, a disk, crashes) is the real one | The model's assumptions written as the driver's contract, checked by the explorer on the real driver | Checked within bounds |

The conclusion this licenses is stated so wherever it is used: the
theorems hold of every run of the model; every Rust step within the
explored bounds refines a step of the model, which an exhaustive
exploration of a deterministic step makes a proof by exhaustion over that
region, given the trusted base (`rustc`, the abstraction, Lean's compiler
for the replay, the exploration's completeness, which its count shows); so
every Rust run that stays within the bounds satisfies the theorems.
Generated functions hold for every input of their domains. For a Rust run
that leaves the bounds, the claim rests on the edges and samples of
generated states, and, where the code only copies, compares and checks
values, on data independence (P4).

## Decisions
- **Lean is the source; nothing proved is derived from Rust.** A Lean chart
  is never generated from Rust. The only data that flows from Rust to Lean
  is a trace, evidence the model judges. This keeps the authority with the
  proof: a change to the Rust code cannot change what was proved.
- **The generic part lives in `longshore_statechart`**, as a Lake package
  inside the crate's directory, not a crate of its own: a chart's Lean form,
  semantics, rules, emitter and replay are the notation's, and every machine
  of the workspace may use them. The crate keeps no Cargo dependency.
- **Lean optional per machine.** A chart may still be declared in Rust; it
  then has no Lean form and no proof. Nothing about such machines changes.
- **Steps, not runs, are replayed.** Each trace line carries its whole state
  before, so lines are independent: they may be deduplicated, sharded and
  replayed in any order, and steps may come from any source (an exploration,
  the stress simulator, a generated state).
- **Outputs are part of a step.** A step's outputs (messages, journal
  requests, events), through the application's abstraction, must equal the
  model's. A replay that compared only states would pass a machine that
  sends the wrong message.
- **Exhaustive by count.** A run records how many events it offered from
  each state and how many steps it wrote; they must be equal. A model's
  properties alone do not show that its exploration finished.
- **Every row replayed.** A refinement run counts the rows its steps took;
  a row of the chart no step took fails the run. This is also what finds an
  emitter error specific to a construct of one chart: its row would mismatch
  when taken.
- **A trace is text**: one step a line, whitespace-separated natural numbers
  and the outcome's label (labels contain no space). Each application gives
  the encoding of its state, event and outputs on both sides. Text is slower
  than an in-process call but needs no foreign-function interface on any
  platform; the in-process library comes only if a measured replay is too
  slow for the budgets.
- **Every domain is bounded below and above.** This crate is for proving
  algorithms and state machines, whose values have known ranges; a domain
  without both bounds has no Rust representation that matches it, and a
  theorem over unbounded numbers says nothing of a value a `u64` cannot
  hold. A Lean domain names its bounds, and they choose the Rust
  representation; nothing unbounded is generated.
- **What can be generated is proved for every input.** Declarations,
  domains and functions in a small expression language are generated from
  Lean together with the proofs that make them total and in range. Code
  outside that language stays hand-written and is held to the model by
  replay. The line between the two is the expression language's, so a
  user moves a function across it by writing it there.
- **No Mathlib.** Proofs use Lean's core (`omega`, `decide`, `simp`), so the
  Lean build stays in CI's budget on CI's machines. The toolchain is pinned
  (`lean-toolchain`).

## The contract

### P0 A chart in Lean
`LongshoreStatechart.Chart` holds a chart over the user's four finite types
of states, signals, guards and actions, each with decidable equality, a
list of all its values in order, and a name: the notation's S0 as data.
A state names its parent or none; its items are, in S0's order, an entry
action, an exit action, an initial transition with an optional action,
shallow or deep history with a default, and its transitions: one or more
triggers and an outcome, which is a target (optionally entered through its
history) or an internal transition, each with an optional action; `pass`;
or a choice with an optional action before it, whose branches each have a
guard or `else` and an outcome, choices nesting. `WellFormed chart` is S3's
rules as one decidable predicate, so `decide` proves it of a concrete
chart, and the semantics' theorems may assume it.

### P1 Semantics in Lean
`LongshoreStatechart.Semantics` gives S1 as a function. A configuration is
the leaf and each history's memory. Given a world (a context type with the
user's guard, action and edge-action functions over it), `start` and
`dispatch` return the configuration and context after, the outcome's label
(`state.TRIGGER[guard]…`, as Rust's `GRAPH.label` prints it), and the
actions run, in order. Labels identify a chart's outcomes (transitions,
internal transitions and branches) uniquely; a theorem states it for
well-formed charts.

### P2 The declaration generated
`lake exe emit <chart>` prints the chart's `signals!` and `statechart!`
declarations, with the header (`machine`, `context`, `event`, `signal`,
`generics`) the user names, a license header and a line saying the file is
generated and from where. The same chart prints the same bytes on every
host. The committed file is held to the output by `scripts/test-lean.sh`
on every pull request, and rewritten with `LONGSHORE_REDRAW=1`; the
Rust crate builds and its ordinary tests run without Lean. A state of the
Lean chart and of the generated machine have the same index; signals too.

### P3 The dispatch held to the semantics
The crate's test machines that together use every construct (`every`,
`qhsmtst`, the toaster, PELICAN) are written in Lean and emitted. A Rust
test walks each from its start, dispatching random signals while a
recording context answers guards at random and logs the guards asked and
the actions run; it writes each step: configuration before (leaf and
history memory), signal, the guard answers in the order asked, the actions
run, the label or none, configuration after. The Lean interpreter replays
each walk with a world that answers guards from the recorded list: it must
ask the same guards in the same order, run the same actions, give the same
label and reach the same configuration. The machine gives its history
memory read-only for this (`Machine::memory`).

### P4 Refinement of a proved model
- **The Rust side** (`longshore_statechart::Trace`, no dependency): a
  writer of steps, each the leaf, history memory and abstract state
  before, the abstract event, the label or none, the abstract outputs, and
  the leaf, memory and abstract state after; `offered(n)` records the
  events a state offered; `finish()` fails unless as many steps were
  written as offered, and reports the rows taken.
- **The Lean side** (`LongshoreStatechart.Replay`): a driver given the
  application's decoders and its model's step (usually the interpreter of
  P1 with the model's world). It judges every line: the model, from the
  decoded state and event, must give the same label, configuration, state
  and outputs, or handle nothing where Rust handled nothing. It prints each
  mismatch with its line (the first few), a count of steps and of
  mismatches, and the rows never taken, and exits non-zero on any
  mismatch or untaken row.
- **Sources of steps**: a stateright model of the machine, exhaustive within
  its bounds; the stress simulator's runs, for depth; and, where the
  application gives a concretization from abstract to Rust state, states
  generated from the model's invariant, for steps no run reaches, their
  values drawn with a bias to the edges of their domains (P6): the bounds,
  their neighbours, the representation's limits and the predicates'
  constants, where a hand-written function that is right on small values
  goes wrong.
- **What a replay establishes.** A machine's step is a deterministic
  function, so a stateright exploration that offered and replayed every
  event of every state within its bounds is a proof by exhaustion that
  every step in that region refines the model, given the trusted base.
  Beyond the bounds it is evidence, not proof, except where the code of
  guards and actions only copies, compares and checks values: then, by
  data independence (Wolper, 1986), small values stand for all, and the
  bounds need only be large enough to tell apart the comparisons the code
  makes. Code that computes with values is moved into P7's expression
  language where it can be, so that it is proved for every input instead.
- **A deliberate bug for each field of the abstract state and outputs**,
  under `--cfg longshore_mutant`, must be caught by the replay, so an
  abstraction that hides a field is found.

### P5 Counting at scale
Coverage counters are kept in shards, one a thread up to a fixed number,
each aligned to its own cache lines, summed by `read` and cleared by
`reset`; no allocation, exact counts. Under `--cfg longshore_explore`
nothing is counted, as `openspec/project.md` already requires of
diagnostics. Measured on 2026-12-09 (M3 Max, release): a dispatch with one
shared table, 317 ns at eight threads; with counting off, 0.93 ns. The
counters alone, in a separate measurement: one shared table, 215 ns a
count at eight threads; a shard a thread, 1.2 ns.

### P6 Domains
A **domain** is a set of integers with a lower and an upper bound and a
predicate, declared in Lean (`LongshoreStatechart.Domain`) and generated
as a Rust type.

- **Its predicate** is written in a small predicate language (`Pred`:
  comparisons between its variables and with constants, `%` by a
  constant, `&&`, `||`, `!`), not as an arbitrary proposition: `Pred.eval` gives it its meaning in Lean, the
  domain's Lean type is `{ x : Int // lo ≤ x ∧ x ≤ hi ∧ p.eval x = true }`,
  and `Pred.toRust` prints the check. The predicate the proofs use and the
  one Rust checks are one value seen two ways.
- **Its bounds choose its representation**: the narrowest of `u8`, `u16`,
  `u32`, `u64`, or the signed ones when `lo < 0`, that holds `[lo, hi]`.
  A domain whose bounds no representation holds is refused.
- **It is generated** as a newtype with a private field, in a module of its
  own: `new(v) -> Option<Self>` checking the bounds and the predicate, the
  one way in; `get(self)`; `MIN` and `MAX`; and `Copy`, `Eq`, `Ord`, `Hash`,
  `Debug`. No other constructor is emitted.
- **The printer is checked**: the generated `new` against `Pred.eval` over
  every value of a representation up to 16 bits, and above that over the
  edges (`lo`, `hi`, their neighbours, the representation's limits, every
  constant in the predicate and its neighbours) and 10,000 values drawn
  from a recorded seed.

A **dependent domain** is one whose bound is another value's field: a
replica's index below its configuration's size, in Lean
`{ i // i < c.size }`. Rust cannot put a value of run time into a type, so:

- **It is nested in a fixed domain.** The bounding field is itself a domain
  with fixed bounds (`GroupSize` at most the planned size), and the
  dependent domain lies inside the fixed one its largest bound gives.
  Every domain thus keeps a lower and an upper bound.
- **It is a token minted by its owner.** The emitter generates the token
  type (`Voter`), with private fields, and one method on the owner's type
  that alone creates it (`Configuration::voter(i) -> Option<Voter>`). The
  Lean theorem quantifies over every owner; the Rust type system
  guarantees no token exists that the owner did not check.
- **It carries its owner's identity** (`Voter` holds the configuration's
  epoch), and the owner's methods that take a token refuse one minted by
  another owner. Where a token never outlives one function, an invariant
  lifetime brand gives the same at no cost; a token stored in a table
  carries the identity.
- **Minting is checked exhaustively**: every owner value of the fixed
  domain against every value of the token's outer domain, both finite and
  small.

A **record** whose fields are related (`durable ≤ committed ≤ prepared`)
is a Lean structure with the relation as a field, generated as a Rust
struct with private fields and a constructor checking the relation in the
predicate language; its operations are P7 functions where they can be,
and hand-written methods held by replay where they cannot.

### P7 Functions between domains
A function from domains to a domain is written in Lean in an expression
language (`Expr`: the arguments, constants, `+`, `-`, `*`, `/` and `%`,
`min`, `max`, comparisons, `if`, explicit widening casts, and the fields
of records), with `Expr.eval` its meaning and `Expr.toRust` its printing.
`Expr.eval` gives each operator Rust's meaning, not Lean's default: `/`
and `%` truncate toward zero on signed integers (`Int.tdiv`, `Int.tmod`).
Each intermediate value has the representation of its operands, which
must agree, and is widened only by a cast written in the expression. The emitter prints
a function only with three proofs, each over every input of its domains:

1. **It lands**: the result lies in the output domain.
2. **It fits**: every intermediate value lies within the Rust
   representation the printer uses for it, so no operation overflows or
   divides by zero; the printed code uses the plain operators, which the
   proof makes exact.
3. **It means what the model says**: `Expr.eval` equals the model's
   definition, when the model states it differently.

When the input domain and the output domain do not match for every input,
the function's type says so on both sides: it returns `Option` in Lean and
in Rust, and the theorem states for which inputs it is `some`. A
conversion between domains is generated as an infallible `From` only when
Lean proves the source domain lies inside the target; otherwise as
`TryFrom`. The printer is checked as P6's is: the generated function
against `Expr.eval`, exhaustively for inputs of up to 16 bits in all, and
above that over the edges of every argument's domain and 10,000 inputs
drawn from a recorded seed.

A generated function holds for every input in its domains, with no bound of
exploration: the replica's rotation, `(v + g) mod n`, is one. The value-size
gap of a hand-written function, which passes small explored values and is
wrong at large ones, does not arise for it.

### How to choose a domain: a guide
- **Name both bounds.** The upper bound is usually the representation's or
  a planned size; the lower is usually 0 or 1. A count of replicas is
  `1 ≤ n ≤ 7` with `n % 2 = 1`, not "a natural number".
- **Make the domain the precondition.** A function that needs `n ≠ 0` takes
  a domain that excludes 0, so its proof needs no hypothesis and its Rust
  needs no check.
- **A bound that is another value's**: a token minted by that value,
  carrying its identity, inside a fixed outer domain (P6).
- **Two values in a relation**: a record with the relation as a field (P6).
- **A result that may leave its domain**: `Option` in the type, the theorem
  saying when it is `some` (P7).
- **A function too rich for the expression language**: hand-written Rust,
  held to the model by replay, its inputs and outputs still domains, so
  the replay's generated states know the edges to try.

### P8 CI
`scripts/test-lean.sh`, run on every pull request beside the explorations:
`lake build` for every Lean package of the workspace (the proofs checked,
`emit` and `replay` compiled), the generated declarations, domains and
functions held to the emitter, the printers' checks of P6 and P7, P3's
walks, and every machine's refinement run. Its budget on CI is
three minutes for the crate's own part; a user's machines state theirs.

## Alternatives considered
| Option | Why not |
|---|---|
| Google's Anneal (Lean over captured MIR) | Rejected 2026-12-09: capture only for x86-64 Linux, Rosetta refused, no dependencies, closures, function pointers or statics, proofs over bytes |
| Aeneas and Charon (Rust translated to Lean) | Proves the code itself, which this change does not; but a compiler driver pinned to a nightly, whole crates translated, `&mut` as backward functions: the fragility Anneal has, and heavier proofs |
| A translator of our own from a Rust subset to Lean | Small and proving more, but the authority runs from Rust to Lean: what is proved would follow the code |
| Verus or Creusot (proofs in Rust) | Proves Rust directly; another verifier and annotation language beside the code, and the paper's proof structure written again for an SMT solver |
| TLA+ with TLC or Apalache | Checks a model, with no link to the code but by hand, and within bounds for TLC; stateright already explores the real code |

## Risks / Trade-offs
- `decide` over a large chart can be slow in the kernel → state the rules
  over rows so a proof is per rule, not per row; measure on the replica's
  chart in its first task; no `native_decide`, which would trust the compiler.
- Two languages for one machine → the Lean chart is the one place its
  structure is edited; the generated Rust is never edited by hand.
- Lean's releases change its library → the toolchain is pinned and moved
  deliberately.
- A trace of a large exploration is large and slow to write → sharding,
  deduplication by state, and the in-process library if a measurement says.
- The abstraction is trusted → kept to field copies where it can be, and a
  mutant for every field.
- The expression language may be too small for a function → it stays
  hand-written and held by replay, its domains still generated; the
  language grows by a construct only with its printing checked.
- Proofs that a function fits its representation add work to every
  generated function → most are discharged by `omega` from the domains'
  bounds; a function whose proof is hard is a sign its domains are too
  wide.
- Changing a chart written in Lean needs Lean installed; changing only the
  code of its guards and actions does not, nor does building or testing
  the Rust crate → stated in `docs/statechart.md`; the Lean package is left
  out of the crate's Cargo package (`exclude`), so a published crate would
  not carry it.

## Migration Plan
Nothing migrates: Rust-declared charts are unchanged. The counters change
inside the crate. `add-vsr`'s replica is the first chart written in Lean.

## Open Questions
- Whether `Classical.choice` should be refused in the theorems of a chart,
  so they stay constructive. One theorem of the spike depends on it
  (`committed_held_by_two`); which tactic brought it in was not traced.

## Evaluation against the Miniature Guide to Critical Thinking
The draft of this change was read against the guide's elements of thought
and intellectual standards (Paul and Elder, `ctx/MiniatureGuideCriticalThinking.pdf`).
Each finding is resolved in the text above.

| Element or standard | Finding on the draft | Resolution |
|---|---|---|
| Purpose, clarity | "Verified end to end" claimed more than the link gives: the code of guards and actions is checked within bounds, not proved | *What is proved, what is checked, what is trusted*; the conclusion stated; Non-Goals: proving hand-written Rust for every input (the third pass below corrected the first resolution, which undersold an exhaustive exploration) |
| Question at issue | "Does the Rust machine do what the model does?" was one question; it is three: structure, semantics, data | P2, P3 and P4, one each |
| Information | The spike's numbers come from a flat chart of two states; nothing was measured for hierarchy or a large chart | Context names their scope; risks: `decide` and trace size measured on the replica first |
| Concepts, precision | "Refinement" was used loosely | P4: per step, under the abstraction, same label, configuration, state and outputs |
| Assumptions | The replay runs compiled Lean, not the kernel: the compiler is trusted | Stated in the trust table, the same definitions used by proofs and replay |
| Assumptions | Abstract numbers are unbounded; Rust's are 64-bit | `add-vsr`: positions use checked arithmetic, so an overflow is a refused state, never a silent wrap |
| Assumptions | A model's environment (bus, disk, crashes) is assumed | The trust table: written as the driver's contract, checked by the explorer |
| Implications, depth | Comparing states alone passes a machine that sends the wrong message | Decisions: outputs are part of a step |
| Implications | An emitter error in a construct the test machines lack would go unseen | Decisions: every row replayed; P3's machines cover every construct |
| Logic, accuracy | The spike showed that a model's properties can pass on an exploration that stopped early | Decisions: exhaustive by count |
| Breadth | Steps from reachable states within bounds miss deep states | P4: the stress simulator, and generated states where a concretization exists |
| Point of view | Users of the crate who do not use Lean | Decisions: Lean optional; ordinary builds and tests need no Lean |
| Relevance, significance | The weak points are the abstraction and the outputs, not the proofs | A mutant for every abstract field; outputs compared |
| Fairness | Alternatives were set aside without their strengths | *Alternatives considered* states what each would prove |
| Precision | Labels were assumed unique | P1: a theorem that labels identify rows in a well-formed chart |
| Completeness | Liveness, which replaying steps cannot show | Non-Goals; `add-vsr` keeps L1 to L6 on stateright and the stress simulator |

A second pass over the change, and over `add-vsr` and `vsr-verification.md`
as amended for it, found these, each resolved:

| Element or standard | Finding | Resolution |
|---|---|---|
| Logic, consistency | `add-vsr`'s model-checking delta still had the chart's rules "checked when the crate compiles", with a scenario of a crate that fails to compile, beside a new requirement that proves them in Lean | Both now prove the rules of the Lean chart's rows, each with a counter-chart; the scenario fails the Lean build |
| Logic, consistency | `vsr-verification.md` still called a rule-breaking chart a "refused fixture" and its rules `const` assertions | Its rules section, Step 0, its levels and its deliberate bugs revised to theorems of the chart's rows |
| Accuracy | The proposal set a per-count figure of the counters alone (1.2 ns) beside per-dispatch figures | Each figure now says what it measures |
| Precision | "Labels identify rows": states and initial rows have no outcome label | P1 and the spec: labels identify outcomes |
| Logic | The replay failed when the model handled what Rust did not, but not the reverse | The spec: the model must handle exactly what Rust handled |
| Implications | Changing a Lean chart needs Lean, which the change did not say; the Lean package would ship in a published crate | Risks; the package excluded from the crate's Cargo package |
| Accuracy | Task 3.2 named four test machines as covering every construct, unchecked | Task 3.2: machines added until the walks take a row of every construct, which the walk's report shows |

A third pass followed the addition of domains (P6) and generated
functions (P7), and of the corrected statement of what a replay
establishes:

| Element or standard | Finding | Resolution |
|---|---|---|
| Accuracy, fairness | "Checked within bounds, not proved" undersold an exhaustive exploration of a deterministic step, which is a proof by exhaustion over its region | The trust table, the conclusion, P4 and the spec: proved by exhaustion within the bounds, given the trusted base; evidence beyond them, but for data-independent code |
| Depth | Small explored values cannot show a function right at large ones | P7: functions in the expression language generated with proofs for every input; P4: generated states biased to the domains' edges |
| Concepts, precision | A domain without an upper bound has no Rust representation that matches its Lean type | Decisions and P6: every domain bounded below and above, the bounds choosing the representation |
| Completeness | Records relate fields to each other, but the predicate language compared only with constants | P6: comparisons between variables |
| Accuracy | Lean's integer division need not be Rust's on signed values | P7: `Expr.eval` gives every operator Rust's meaning (`Int.tdiv`, `Int.tmod`) |
| Precision | "Samples" and the representation of intermediate values were unstated | P6, P7: 10,000 values from a recorded seed; intermediates in their operands' representation, widened only by an explicit cast |
| Logic | A token minted by one owner could be used with another | P6: tokens carry their owner's identity, checked where taken |
| Implications | The expression language decides what can be proved for every input | Decisions: the line is the language's; Risks: a function outside it stays held by replay |
