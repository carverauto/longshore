## Context
An algorithm's or a protocol's core is where correctness matters most and
testing reaches least: a replication protocol's view change, a log's
recovery, a cache's consistency. longshore checks such cores today with
stateright and its own explorer, within bounds, over hand-written code.
This change makes the core *generated*: written once in Lean, its theorems
proved there, and the Rust that ships generated from it.

The intent, as stated by the change's owner: **generate the entire
algorithm or core from the proved Lean model to a safe Rust implementation
that is correct by construction through its equivalence to the Lean model,
and explored to be safe within its explicit bounds.**

What exists:

- `longshore_statechart` (archived `add-statechart`, contract S0 to S6): a
  statechart declared once in Rust, its dispatch, its graph as data, its
  drawing, its coverage counters.
- stateright (the fork `marvin-hansen/stateright`) and longshore's explorer,
  which explore real code within bounds.
- The spike `bench/spikes/lean-refinement/` (2026-12-09): a flat chart of
  two states written in Lean, its theorems proved for every run (only
  Lean's standard axioms), its Rust declaration generated from Lean, and
  every step stateright explored (136,124) replayed by the compiled Lean
  model with no mismatch; a deliberate bug gave 1,712 mismatches, the first
  at the step where it shows. A first version passed while exploring 2,071
  of those steps: stateright stops once each `sometimes` property has an
  example. The spike's guards and actions were hand-written; this change
  generates them too.

## Where the idea comes from
The idea is not new, and this change takes it from where it has been
proved in service.

- **Model-based engineering in avionics.** Flight software moved from
  hand-written code to code generated from models because a code generator
  can be qualified once, while every hand-written line has to be verified
  every time. SCADE (from the synchronous languages Esterel and Lustre of
  the 1980s; today Ansys SCADE Suite) generates C from models of dataflow
  and state machines, and its generator, KCG, is qualified under DO-178B
  and DO-178C as a development tool at the highest software level, A;
  Airbus has used SCADE-generated code in its fly-by-wire software. The
  standards made this a method: DO-178C with its supplements DO-330 (tool
  qualification), DO-331 (model-based development) and DO-333 (formal
  methods), which lets a proof stand in for some testing. **This change's
  central decision, that the core is generated and the generator is the
  thing to trust, is avionics' decision**, brought to safe Rust and to a
  model whose properties are proved rather than reviewed. The point was
  raised in this change's review on 2026-12-09, against an earlier draft
  that left guards and actions hand-written.
- **Statecharts generated as code.** SCADE's state machines (Safe State
  Machines) descend from Charles André's SyncCharts, which descend from
  David Harel's statecharts ("Statecharts: a visual formalism for complex
  systems", 1987). `longshore_statechart` draws its charts in Miro Samek's
  Linear Statechart Notation (2026).
- **Back-to-back testing.** Model-based development in automotive
  (Simulink with Embedded Coder or TargetLink, under ISO 26262) runs the
  model and the generated code on the same inputs and compares them,
  in the loop of the model, of the software and of the processor. This
  change's replay of every explored step against the Lean semantics is that
  practice, made exhaustive within bounds.
- **Verified code generated from proved models.** HACL\* proves
  cryptography in F\* and extracts it to C through a small tool (KaRaMeL);
  the result ships in Firefox, the Linux kernel and Python. Verdi (Coq,
  2015) proves distributed protocols and extracts them; IronFleet (Dafny,
  2015) proves a replicated system against its protocol. CompCert proves a C
  compiler correct; seL4 proves a kernel down to its binary. Ferrocene is a
  Rust toolchain qualified under ISO 26262 and IEC 61508. This change sits
  among them: proofs as in Verdi and IronFleet, generation as in HACL\*, a
  qualifiable generator as in SCADE, a qualified compiler available as
  Ferrocene.
- **Bounded exhaustive exploration** of the real code, as stateright's actor
  models and longshore's explorer already do, here checking the generated
  code against the model's semantics step by step.

What is new is the combination: a statechart as the structure shared by
proof and code; domains bounded on both sides as the link between Lean's
numbers and Rust's; dispatch flattened and proved in Lean; and exhaustive
back-to-back testing as the evidence for every core while the generator's
own proof is still ahead.

## Goals / Non-Goals
- Goals: a core written once, in Lean, in a language whose semantics is a
  Lean function; its theorems proved over that semantics; every way a step
  could fail proved impossible before anything is generated; the whole core
  generated as safe Rust that allocates nothing and cannot panic; the
  dispatch flattened and proved; explicit bounds declared with the model and
  a generated exploration within them; every explored step replayed
  against the Lean semantics; a receipt for every core; traceability from
  the reference to the generated line; generated cores as fast as
  hand-written ones; a generator small enough to be qualified.
- Non-Goals: a core of longshore itself (to be rewritten on this change
  separately); proofs of liveness; the printer's proof, which is the next
  milestone, not this change; parsing bytes into typed messages, which stays
  at a core's hand-written, fuzzed edge; I/O, which stays in a hand-written
  driver under its contract; Mathlib; general Rust generation beyond `Core`.

## What is proved, what holds by construction, what is checked, what is trusted

| Claim | How it is held | Strength |
|---|---|---|
| The core's theorems hold for every run | Lean proofs about `Core.eval` of the core (directly or through a denotation proved equal), checked by Lean's kernel; `#print axioms` lists only Lean's standard axioms | Proved, no bound |
| No step can fail: no overflow, no index out of bounds, no division by zero, no outbox overrun, every value in its domain | Proof obligations (G3), each proved before the emitter prints anything | Proved, every input of every domain |
| The flat dispatch is the chart's hierarchical semantics | A theorem of the library, for every well-formed chart (G4) | Proved, once for all charts |
| The generated Rust means what `Core.eval` means | The emitter prints `Core` syntax-directed (G5); every explored step is replayed against `Core.eval` (G8); every construct of the printer has its own tests | By construction, given the printer; checked back to back. The printer's proof is the next milestone |
| The machine code means what the Rust means | `rustc`, or a qualified toolchain such as Ferrocene | Trusted, or qualified |
| Every generated step within the declared bounds agrees with the model | Exhaustive exploration of the generated core, every event offered replayed (G7, G8) | Proved by exhaustion within the bounds, for the build that ran them: the binary the printer and the compiler produced was run, so neither is trusted there. It holds for a shipped build only as far as that build is the tested one (same compiler, flags and target); beyond the bounds, by construction alone |
| The edge (bytes to typed messages) and the driver (I/O) | Hand-written: the edge fuzzed and property-tested, the driver explored under its contract | Checked; outside the generated core |
| The Lean model represents its reference | A traceability table from the reference to the model, the reference's own correctness argument carried out in Lean, the reference's scenarios as Lean examples | Reviewed; no tool proves it |
| Lean's kernel | Small, and re-checkable by independent kernels | Trusted |
| Lean's compiler, for the replay only | Runs `Core.eval` compiled; the definitions proved are the ones run | Trusted; it judges, it does not ship |

The conclusion this licenses: the theorems hold of every run of the model;
the generated Rust is the model's own code by construction, given the
printer; and every step within the declared bounds was shown by exhaustion
to agree with it, in the build that ran them, independently of the printer
and the compiler. So every run of the shipped core satisfies the theorems,
given the printer and the compiler; and within the bounds, for a shipped
build that is the tested one, independently of both. The back-to-back run
is therefore made with the release profile and target that ship.

## Decisions
- **Generation is the key, after avionics.** The core is generated, never
  hand-written; the generator is the one tool to trust, and so the one to
  make small, deterministic and qualifiable. Back-to-back testing is the
  evidence for each core while the printer's proof is ahead.
- **Lean is the source; nothing flows from Rust into what is proved.** No
  Lean definition is generated from Rust. The only data that flows from Rust
  to Lean is a trace, which the Lean semantics judges.
- **The core is a language embedded in Lean (`Core`), not ordinary Lean.**
  A generator needs the program as data with a semantics it can be held to.
  `Core` programs are Lean values with readable syntax (Lean macros);
  `Core.eval` is their meaning; proofs reason about `Core.eval`, or about an
  ordinary Lean function a tactic proves equal to it. Translating Lean's own
  elaborated terms to Rust was rejected: it puts a large, fragile translator
  in the trusted chain.
- **The dispatch is flattened in Lean and proved, not left to the macro.**
  The library computes, for each leaf and signal, the outcomes in order with
  their exits, actions and entries, and proves the table equal to the
  hierarchical semantics for every well-formed chart; the emitter prints a
  plain `match`. Then the macro is not in a generated core's trusted chain,
  and dispatch is faster (a flattened machine took 4.1 ns an event against
  7.4 ns declared, `bench/results/statechart-dispatch.md`). The macro stays
  for machines declared in Rust.
- **Every domain is bounded below and above.** This is for algorithms and
  state machines, whose values have known ranges; a domain without both
  bounds has no Rust representation that matches it, and nothing unbounded
  is generated.
- **No failure path in a generated core.** Recursion and unbounded loops do
  not exist in `Core`; every operation that could fail in Rust carries a
  proof that it does not; the generated module forbids `unsafe`, allocates
  nothing, and has no `panic!`, `unwrap`, `expect` or `unreachable!`.
- **Explicit bounds are part of the model.** The bounds a core is explored
  within are declared in Lean beside it, generated into the exploration, and
  written on its receipt: "explored within its bounds" names the bounds.
- **The core's types are the model's types.** A generated core's state,
  events and outputs are generated from the same `Core` declarations the
  model uses, and so is the trace's codec: no hand-written abstraction
  stands between the Rust and the Lean of a generated core.
- **Hand-written code is the edge and the driver only.** Bytes become typed
  events at a hand-written, fuzzed edge; I/O happens in a hand-written driver
  under its contract; between them, everything is generated.
- **The library lives in `longshore_statechart`**, as a Lake package in its
  directory (`LongshoreStatechart`), left out of its Cargo package; the crate
  keeps no Cargo dependency, and a crate using a generated core needs no Lean
  to build or test.
- **No Mathlib.** Proofs use Lean's core (`omega`, `decide`, `simp`), so the
  Lean build stays within CI's budget on CI's machines; the toolchain is
  pinned.

## The contract

### G1 `Core`, the language
- **Types.** Domains (G2); `bool`; records of named fields; fixed arrays
  `[T; N]` whose length is a constant; enumerations whose variants carry
  fields (events, messages, outputs); tokens (G2); the outbox, a bounded
  sequence of outputs of fixed capacity.
- **Expressions**, each with Rust's meaning: the arguments, constants and
  fields; `+`, `-`, `*`, `/`, `%`, with `/` and `%` truncating toward zero on
  signed values (`Int.tdiv`, `Int.tmod`); `&`, `|`, `^`, `<<`, `>>`;
  comparisons; `min`, `max`; `if`; `match` on an enumeration, exhaustive;
  construction of records and variants; indexing an array by a value of a
  domain within its length; explicit widening casts and checked narrowing
  conversions. Each intermediate value has its operands' representation,
  which must agree.
- **Statements**: `let`; assignment to a field of the state, or to an
  element of an array in it; `for` over the values of a domain; `emit` of an
  output into the outbox; calls to other functions of the core.
- **Functions**: parameters and results of `Core` types; a guard reads the
  state and the event; an action may also assign to the state and emit. The
  call graph is acyclic: no recursion.
- **Semantics**: `Core.eval`, a total Lean function, gives every program its
  meaning; `Core.check`, decidable, types it. A program that does not check
  is refused before anything else.

### G2 Domains, tokens and records
- **A domain** is a set of integers with a lower bound, an upper bound and a
  predicate in a small predicate language (comparisons between its
  variables and with constants, `%` by a constant, `&&`, `||`, `!`), whose
  Lean type is `{ x : Int // lo ≤ x ∧ x ≤ hi ∧ p.eval x = true }`. Its bounds
  choose the narrowest Rust integer type that holds them; a domain without
  both bounds, or that no Rust type holds, is refused. It is generated as a
  newtype with a private field and one constructor returning `None` outside
  the domain, `get`, `MIN`, `MAX`, and the usual derives.
- **A dependent domain** (a replica's index below its configuration's size,
  `{ i // i < c.size }`) is a **token** minted by its owner: generated with
  private fields and one method on the owner's type that alone creates it;
  it carries the owner's identity, which the owner's methods taking it
  check; it lies within a fixed outer domain, so it too has both bounds.
- **A record** whose fields are related (`durable ≤ committed ≤ prepared`)
  carries the relation as a predicate over its fields; its constructor
  checks it, and every `Core` function that assigns to it proves it kept.
- **Checked against its meaning**: each generated constructor against the
  predicate's `eval`, over every value of a representation of up to 16 bits,
  and above that over the edges (the bounds, their neighbours, the
  representation's limits, the predicate's constants and their neighbours)
  and 10,000 values drawn from a recorded seed.

### G3 Obligations discharged before generation
For every function of a core, over every input of its domains and every
state its record's predicate admits, Lean must prove before the emitter
prints it:
1. every intermediate value lies within the representation printed for it;
2. every index lies within its array's length;
3. every divisor and every modulus is not zero;
4. every shift is narrower than its operand;
5. every value assigned to a domain or a record lies in it;
6. the outputs one step can emit fit the outbox's capacity;
7. every `match` is exhaustive (by `Core.check`).

A core whose obligations are not all proved is not generated, and the
emitter names the obligation and the function. Termination needs no
obligation: `Core` has no recursion, and its loops run over bounded
domains.

### G4 Charts, and their dispatch flattened
A chart in `Core` has every construct of the notation (S0): states and
their parents, entry and exit actions, initial transitions with actions,
shallow and deep history, transitions with one or more triggers, targets
entered directly or through history, internal transitions, `pass`, nested
choices after an optional action. Its guards and actions are `Core`
functions. `WellFormed` is the notation's rules (S3) as a decidable
predicate. The library gives the notation's semantics (S1) as a function,
and `flatten`, which computes for each leaf and signal the ordered
outcomes, each with its guards, its exits, its action, its entries and its
target leaf and history update. One theorem of the library proves, for
every well-formed chart, that dispatching through the flat table is the
hierarchical semantics. Labels (`state.TRIGGER[guard]…`, as `GRAPH.label`
prints them) identify the chart's outcomes uniquely, also a theorem.

### G5 The whole core generated as safe Rust
`lake exe emit <core>` prints one Rust module for a core: its domains,
tokens, records and enumerations; its functions; its state type with the
flat dispatch as a `match` on leaf and signal; its `GRAPH` (for drawing and
coverage, through `longshore_statechart`'s runtime types) and coverage
marks; its trace codec (G8); and its exploration (G7). The module:

- forbids `unsafe` (`#![forbid(unsafe_code)]`), allocates nothing, and
  contains no `panic!`, `unwrap`, `expect`, `unreachable!` or indexing
  that G3 has not proved in bounds;
- is the same bytes on every host for the same core;
- names, on every generated item, the `Core` definition it came from and the
  reference section that definition carries (`@[ref "VR Revisited §4.2"]`);
- passes `cargo clippy -- -D warnings` under the workspace's lints;
- is committed, held to the emitter's output by `scripts/test-lean.sh` on
  every pull request, and rewritten with `LONGSHORE_REDRAW=1`.

A crate using a generated core builds and runs its ordinary tests without
Lean. The generated core is driven by a hand-written driver through the
core's events and outputs only.

### G6 Traceability
Each `Core` definition may carry the section of its reference it
implements. The emitter writes, beside the module, the table from each
reference section to its `Core` definitions and their generated items, and
from each theorem to the reference's claim it proves, so a reviewer can
read the chain from the reference to a line of Rust in both directions.

### G7 Explicit bounds, and the exploration generated
A core declares, in Lean beside its model, the bounds it is explored
within: its initial states, and for each field of its events a finite range
inside its domain. The emitter generates a stateright model of the
generated core over those bounds, offering every event the bounds allow
from every state, with the core's invariants (written as `Core` predicates,
and proved in Lean) as `always` properties, and the scenarios it must
reach as `sometimes` ones. The bounds are written on the core's receipt.

### G8 Back-to-back testing
Every step the generated exploration takes, and every step of a stress
simulator where the core has one, is written to a trace by the generated
codec: the leaf and state before, the event, the outcome's label, the
outputs, the leaf and state after. The compiled Lean semantics replays
every line and must reach the same label, state and outputs, or handle
nothing where Rust handled nothing. A run fails unless it replayed as many
steps as its states offered events, and unless every outcome of the chart
was taken. States generated from the model's invariants, with values drawn
at their domains' edges, add steps no run reaches. Lines carry their whole
state before, so they are independent: deduplicated, sharded, replayed in
any order. For a generated core this checks the printer and the compiler
together, step by step, against the semantics the theorems are about. The
run is made with the release profile and the target that ship, so the
binary checked is the binary shipped.

### G9 A receipt for every core
The emitter and the replay write a receipt beside the generated module: the
core and its reference; every theorem and the axioms it depends on; the
obligations proved; the generator's version and the Lean toolchain; the
bounds explored, the states, the steps offered and replayed, the outcomes
covered, the mismatches (none, or the run fails); the Rust toolchain. It is
the evidence a reviewer, an auditor or a customer reads, and it states what
is proved, what holds by construction and what was explored, in the words
of this design's table.

### G10 Generated cores as fast as hand-written ones
A generated core's step is measured against the same core written by hand
in the same shape (the spike's machine first), and must be no slower at the
median of five runs; dispatch is a flat `match`, integers are plain
operators the obligations make exact, and nothing is allocated.

### G11 Machines declared in Rust
`statechart!` keeps working for machines declared in Rust. Its dispatch is
held to the Lean semantics: the crate's test machines that together use
every construct are written in `Core` and their declarations emitted for the
macro; random walks of each, with a recording context answering guards at
random and logging guards asked and actions run, are replayed by the Lean
semantics, which must ask the same guards in the same order, run the same
actions, give the same labels and reach the same configuration (leaf and
history memory, which the machine gives read-only). A machine declared in
Rust may be replayed against a Lean model as G8 does, through an
abstraction its application writes and a deliberate bug for every abstract
field; such a machine's code is hand-written, and its receipt says so.

### G12 Counting at scale
Coverage counters are kept in shards, one a thread up to a fixed number,
each on cache lines of its own, summed when read and cleared when reset;
no allocation, exact counts. Under `--cfg longshore_explore` nothing is
counted. Measured on 2026-12-09 (M3 Max, release): a dispatch with one
shared table, 317 ns at eight threads; with counting off, 0.93 ns; the
counters alone, one shared table 215 ns a count at eight threads, a shard a
thread 1.2 ns.

### G13 CI
`scripts/test-lean.sh`, on every pull request beside the explorations:
`lake build` (the library's theorems, every core's theorems and
obligations, `emit` and `replay` compiled), every generated module held to
the emitter, the printers' checks (G2) and their per-construct tests, the
walks of G11, and every core's back-to-back run with its receipt. The
library's own part stays within three minutes on CI; a core states its own
budget.

## How to choose a domain: a guide
- **Name both bounds.** A count of replicas is `1 ≤ n ≤ 7` with
  `n % 2 = 1`, not "a natural number"; an op number is bounded by what the
  log can hold in its lifetime, not by `u64::MAX` for want of thought.
- **Make the domain the precondition.** A function that needs `n ≠ 0` takes
  a domain without 0, and its obligation is discharged by the domain.
- **A bound that is another value's**: a token minted by that value,
  carrying its identity, inside a fixed outer domain.
- **Values in a relation**: a record carrying the relation.
- **A result that may leave its domain**: `Option` in the type, the theorem
  saying when it is `some`; a conversion is `From` only where Lean proves the
  source within the target, `TryFrom` otherwise.
- **Something `Core` cannot express** (parsing bytes, I/O): the edge or the
  driver, hand-written, its inputs and outputs still domains.

## Qualification readiness
Nothing here is certified, and this change claims no certification. It is
built so that qualification, where a user needs it, has its evidence:

- **A small generator** printing a small language syntax-directed, each
  construct with its own tests; the printer is the one part whose
  correctness is not proved.
- **A documented semantics of its input**, `Core.eval`, which is the
  semantics the proofs use.
- **Deterministic output and traceability** from reference to generated
  line (G5, G6), as DO-331's model-based development expects.
- **Back-to-back evidence for every core** (G8), as model-based development
  practices it, exhaustive within declared bounds.
- **The next milestone**: a Lean semantics of the Rust subset the emitter
  prints, and a proof that the printer preserves `Core.eval` into it. With
  that and a qualified compiler (Ferrocene), the chain from a proved model
  to machine code has no unproved link but the compiler's qualification and
  the model's faithfulness to its reference.

## Alternatives considered
| Option | What it offers | Why not here |
|---|---|---|
| Hand-written Rust checked against a Lean model (this change's earlier draft and the spike) | Simple; every step within bounds proved by exhaustion | Hand-written code is what generation removes; its link beyond the bounds is evidence only |
| SCADE (KCG) and Simulink with Embedded Coder | Qualified generation, decades in service | Proprietary; generate C; models are reviewed and model-checked, not proved in a proof assistant; the precedent this change follows, not a tool it can use |
| Google's Anneal (Lean over captured MIR) | Proofs about compiled Rust | Rejected 2026-12-09: x86-64 Linux only, Rosetta refused, no dependencies, closures, function pointers or statics, proofs over bytes |
| Aeneas and Charon (Rust translated to Lean) | Proofs about the Rust as written | Authority runs from the code to the proof; a compiler driver pinned to a nightly; heavier proofs |
| Verus or Creusot (proofs in Rust) | Proofs of the Rust as written, by an SMT solver | Hand-written code remains, with annotations; a reference's proof written again for a solver |
| F\* with KaRaMeL, as HACL\* does | Proved code extracted to C, in service | Targets C; a different proof language and toolchain |
| Coq extraction, as Verdi does | Proved protocols extracted | Targets OCaml, with a garbage collector and allocation, against longshore's first principles |
| Translating Lean's elaborated terms to Rust | No embedded language to learn | A large, fragile translator in the trusted chain |

## Risks / Trade-offs
- Writing a core in an embedded language is less fluent than writing Rust
  or plain Lean → Lean macros give it a readable syntax; the spike's machine
  and the test machines are the first worked examples.
- Proofs about `Core.eval` are heavier than about plain functions → a
  denotation tactic proves each definition equal to a plain Lean function,
  and the protocol proofs use that.
- Obligations add work to every function → most are discharged by `omega`
  from the domains' bounds; one that is hard is a sign a domain is too wide.
- The language may lack a construct a core needs → it grows by one construct
  at a time, each with its semantics, its printing, its tests and its
  obligations; what cannot be expressed stays at the edge or in the driver.
- Generated code must be as fast as hand-written (G10) → it is measured
  first, on the spike's machine.
- Lean's releases change → the toolchain is pinned and moved deliberately.
- `decide` on a large chart can be slow in the kernel → the flattening is
  proved once for all charts, not per chart; no `native_decide`.

## Migration Plan
Nothing migrates. Machines declared in Rust are unchanged. The first
generated core is the spike's machine, moved onto the library; a core of
longshore follows on its own change.

## Open Questions
- Whether `Classical.choice` should be refused in a core's theorems, so they
  stay constructive. One theorem of the spike depends on it
  (`committed_held_by_two`); the tactic that brought it in was not traced.
- The name: `longshore_statechart` now holds a language, a generator and a
  checker as well as the notation; `stategraph` was proposed for it, and for
  a repository of its own once a core of longshore has been generated and
  proved on it.

## Evaluation against the Miniature Guide to Critical Thinking
Read against the guide's elements of thought and intellectual standards
(Paul and Elder, `ctx/MiniatureGuideCriticalThinking.pdf`). The first three
passes reviewed the earlier draft, in which guards and actions were
hand-written and checked; their findings that still apply are kept, with
where this design meets them. The fourth pass reviewed this design.

| Pass | Element or standard | Finding | Where it is met |
|---|---|---|---|
| 1 | Purpose, clarity | "Verified end to end" claimed more than the link gave | *What is proved…*: each claim with its strength; the conclusion stated with its conditions |
| 1 | Question at issue | One question was three: structure, semantics, data | G4 (structure and semantics proved), G5 (generated), G8 (checked back to back) |
| 1 | Information | The spike's numbers come from a flat chart of two states | Context names their scope; G10 and Risks measure first |
| 1 | Assumptions | The replay runs compiled Lean, not the kernel | The table: Lean's compiler judges, it does not ship |
| 1 | Implications, depth | Comparing states alone passes a core that sends the wrong message | G8: outputs compared |
| 1 | Logic, accuracy | An exploration that stopped early passed | G8: exhaustive by count; G7: an `always` property in every generated exploration |
| 1 | Breadth | Bounded steps miss deep states | G8: stress runs and states generated at domains' edges |
| 1 | Point of view | Users of the crate who do not use Lean | G5: no Lean to build or test; G11: Rust-declared machines unchanged |
| 2 | Logic | The replay failed one way only | G8: the same label, state and outputs, or nothing handled on both sides |
| 2 | Implications | Changing a core needs Lean; the Lean package would ship in a published crate | Decisions: left out of the Cargo package; G5: building needs no Lean |
| 3 | Accuracy, fairness | "Checked, not proved" undersold an exhaustive exploration | The table and the conclusion: proved by exhaustion within the bounds |
| 3 | Concepts | A domain without an upper bound has no matching Rust type | Decisions and G2: both bounds, always |
| 3 | Accuracy | Lean's integer division need not be Rust's | G1: Rust's meaning for every operator |
| 4 | Purpose | The earlier draft's purpose was checking hand-written code; the owner's intent is generation | Context states the intent; Decisions: generation is the key; Non-Goals exclude hand-written cores |
| 4 | Assumptions | Generation moves trust to the printer, unstated in the earlier draft | The table: the printer, by construction and checked back to back; *Qualification readiness*: its proof the next milestone |
| 4 | Assumptions | The macro's dispatch would sit in every generated core's trusted chain | Decisions and G4: dispatch flattened in Lean and proved for every chart; the macro only for Rust-declared machines |
| 4 | Depth | A generated step could still fail in Rust (overflow, index, division, outbox) | G3: each a proof obligation before generation; G5: no failure path |
| 4 | Concepts, precision | "Explored within its bounds" did not say where the bounds are written | G7: declared in Lean, generated, on the receipt |
| 4 | Implications | An application's abstraction stood between Rust and Lean, trusted | Decisions: a generated core's types and codec are the model's; the abstraction only for Rust-declared machines (G11) |
| 4 | Relevance, significance | Without a stated end, "qualifiable" is a slogan | *Qualification readiness*: what exists, and the printer's proof as the next milestone |
| 4 | Fairness | The idea's origin was not attributed | *Where the idea comes from* |
| 4 | Breadth | What `Core` cannot express was left implicit | Decisions: the edge and the driver; the guide's last item |
| 4 | Clarity | Four names (chart, machine, core, model) used loosely | Context and G1: a *core* is generated from a *model* in `Core`; its *chart* is its structure; a *machine* is a Rust-declared chart |
| 4 | Logic, accuracy | The back-to-back row claimed the agreement within bounds "given the printer and the compiler"; the replay runs the binary they produced, so within the bounds it needs neither, but holds for a shipped build only if that build is the tested one | The table and the conclusion corrected; G8 run with the release profile and target that ship |
| 4 | Accuracy, fairness | The proposal said nothing comparable is in common use, a claim of absence no one can check | The proposal: nothing comparable *known to us* |
