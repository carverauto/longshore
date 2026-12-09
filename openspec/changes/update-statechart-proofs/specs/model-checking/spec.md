## ADDED Requirements

### Requirement: Refinement of a proved model
Each machine SHALL be checked to refine its model when its chart is
written in Lean and its model's theorems are proved there: every step its checks
take SHALL be written to a trace, with the configuration and the abstract
state before, the abstract event, the outcome's label or none, the
abstract outputs, and the configuration and abstract state after, each
through the application's abstraction; and the compiled Lean model SHALL
judge every line, failing on any step for which it, from the same
configuration, state and event, does not give the same label,
configuration, state and outputs, or does not handle exactly what Rust
handled.
Steps SHALL come from a stateright model of the machine, exhaustive within
stated bounds, from the stress simulator where the machine has one, and
from states generated from the model's invariant where the application
gives a concretization, their values drawn with a bias to the edges of
their domains. A run SHALL fail unless it wrote as many steps as
its states offered events, and unless every row of the chart was taken. A
deliberate bug for each field of the abstract state and of the outputs
SHALL be caught. The Lean side SHALL be generic (`LongshoreStatechart`);
each application SHALL give its decoders, its model and its abstraction.
What the run establishes SHALL be stated as it is: since a machine's step
is deterministic, an exhaustive exploration whose every offered event was
replayed is a proof by exhaustion that every step within its bounds
refines the model, given the trusted base (`rustc`, the abstraction,
Lean's compiler for the replay); beyond the bounds it is evidence, except
for code that only copies, compares and checks values, for which small
values stand for all.

#### Scenario: The implementation refines its model
- **WHEN** a machine's exploration is replayed against its Lean model
- **THEN** every step matches, the count of steps equals the count of events offered, and every row was taken

#### Scenario: A wrong message
- **WHEN** a guard's code is changed so that the machine sends a message the model does not, and reaches the state the model reaches
- **THEN** the replay fails on the outputs of that step

#### Scenario: An exploration that stopped early
- **WHEN** a stateright model of the machine has only `sometimes` properties and stops once each has an example
- **THEN** the run fails, since fewer steps were written than events offered

## MODIFIED Requirements

### Requirement: Diagnostics omitted from explored builds
Explorations SHALL be built under `--cfg longshore_explore`, under which
state kept only for diagnostics (counters read only by getters, the
simulator's trace hash and packet log, `Net`'s coverage tables, a
statechart's coverage counters, and the models' statistics and traces)
SHALL be zero-sized or absent, so that no replay builds or updates it.
State that any behaviour reads SHALL NOT be treated as a diagnostic.
Builds without the cfg SHALL keep every diagnostic as before.

#### Scenario: Same states without diagnostics
- **WHEN** an exploration runs under `longshore_explore`
- **THEN** it covers the same number of states as the same exploration
  counted with the diagnostics present, and the digests read no
  diagnostic field

#### Scenario: Real-world builds unchanged
- **WHEN** any crate is built and tested without `longshore_explore`
- **THEN** its diagnostics and the seeded tests' trace hashes are as
  before
