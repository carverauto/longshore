## ADDED Requirements

### Requirement: Coverage from a statechart
A machine declared with `statechart!` and checked by models SHALL report
its coverage from its graph, beside any cases its explorations list by
hand: after a coverage run, every state never entered and every
transition and branch never taken SHALL be named, with the signals each
leaf ignored, and the run SHALL write the machine's observed drawing
beside its declared one, as build output. A coverage run SHALL be a
process of its own that runs its models one after another, reading and
resetting the counts between them, since they are kept per machine type
in a process: a test target of its own, or a test of a harnessed binary,
not run with the others, that another test runs the binary again to run
alone. It SHALL fail when a row it names as a model's target is not
taken. A row counted as taken was executed; that its result was seen is
what each model's reachability properties show. `longshore_wal`'s log
machine SHALL be the first so reported.

#### Scenario: An unreached branch named
- **WHEN** no model of a coverage run takes a branch
- **THEN** the run names the branch and the observed drawing marks its row

#### Scenario: A target missed
- **WHEN** a coverage run names a transition as a model's target and the model never takes it
- **THEN** the run fails, naming the model and the transition
