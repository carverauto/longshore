## ADDED Requirements

### Requirement: Coverage from a statechart
A machine declared with `statechart!` and explored SHALL report its
coverage from its graph rather than from cases listed by hand: after a
coverage run, every state never entered and every transition and branch
never taken SHALL be named, with the signals each leaf ignored, and the
run SHALL write the machine's observed drawing beside its declared one,
as build output. A coverage run SHALL be a test target of its own that
runs its models one after another, reading and resetting the counts
between them, since they are kept per machine type in a process. It
SHALL fail when a row it names as its target is not taken. A row counted
as taken was executed; that its result was seen is what each model's
reachability properties show. `longshore_wal`'s log machine SHALL be the
first so reported.

#### Scenario: An unreached branch named
- **WHEN** an exploration's bounds keep a branch from being taken
- **THEN** the run names the branch and the observed drawing marks its row

#### Scenario: A target missed
- **WHEN** an exploration names a transition as its target and its bounds never take it
- **THEN** the exploration fails, naming the transition
