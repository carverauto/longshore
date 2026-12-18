## ADDED Requirements

### Requirement: A generated core replaces code only after comparison
A generated core SHALL replace hand-written code only after both ran
side by side on every sequence of calls within the comparison's stated
bounds, on random sequences at production sizes, and under the
hand-written code's tests, with every return value and every
observable value compared. A difference SHALL be accepted only where
the generated code is stricter or safer, and SHALL then be documented.

#### Scenario: The deadline tables agree
- **WHEN** the comparison of the hand-written and the generated
  deadline table runs
- **THEN** it reports no difference, or only documented ones in which
  the generated table is stricter or safer

#### Scenario: A planted difference
- **WHEN** a test plants a change in the hand-written table that makes
  `next_due` return a slot that is not due
- **THEN** the comparison fails and names the sequence of calls

### Requirement: The shipped core is the checked core
The core Longshore ships SHALL be generated from the production
configuration of a specification whose checked configuration passed
UltraState's checks and whose proof passed the proof gate, and the two
generated cores SHALL differ only in their sizes.

#### Scenario: CI checks the component
- **WHEN** CI runs on a change to `verify/tcp_deadlines/` or to the
  generated crates
- **THEN** it regenerates both cores, compares them but for their
  sizes, checks the receipt and runs the proof gate

### Requirement: A generated core is published without dependencies
A generated core SHALL be `no_std`, allocate nothing, contain no
`unsafe` and depend on no crate, so that a published Longshore crate
can depend on it. Its check crate SHALL NOT be published.

#### Scenario: The package check
- **WHEN** a published manifest names `longshore_tcp_deadlines_check`
- **THEN** the package check refuses it

### Requirement: A generated core performs alike
Before it replaces hand-written code, a generated core SHALL be
benchmarked against it, and no benchmarked case SHALL be more than
10 % slower without the slowdown being investigated and reported.

#### Scenario: The deadline benchmark
- **WHEN** `tcp_deadlines` runs at 64, 1,024 and 16,384 slots
- **THEN** each case of the generated table is within 10 % of the
  hand-written one, or the report names the case and its cause
