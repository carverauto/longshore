## MODIFIED Requirements

### Requirement: Four checks from the first commit
The cache SHALL be built under four checks that exist before the code they check: deterministic simulation with injected faults, exhaustive exploration of its state machines with `ultrastate_sweep`, concurrency model checking with loom of everything more than one thread touches, and mutation testing with `cargo-mutants`. Each group of `tasks.md` SHALL add its code together with its part of all four, and SHALL not be marked done while any of them fails for that code.

#### Scenario: The harness comes first
- **WHEN** the crate `longshore_s3_cache` is created
- **THEN** its simulator rig, its first exploration, its loom test target and its mutation run exist and pass in continuous integration before any tier, fill or request code is merged

#### Scenario: A group is closed
- **WHEN** a group of tasks is marked done
- **THEN** the simulation tests, the explorations with their deliberate bugs, the loom models and the mutation run all pass for the code that group added
