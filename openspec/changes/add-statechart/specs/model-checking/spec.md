## ADDED Requirements

### Requirement: Coverage from a statechart
A machine declared with `statechart!` and explored SHALL report its
coverage from its graph rather than from cases listed by hand: after a
run, every state, transition and branch the run never took SHALL be named,
with the signals each leaf ignored, and the run SHALL write the machine's
observed drawing beside its declared one. Models whose coverage is reported
SHALL run one after another in a process, or in separate processes, since
the counts are kept per process. An exploration SHALL fail when a
transition it names as its target is not taken. `longshore_wal`'s log machine SHALL be the first so reported.

#### Scenario: An unreached branch named
- **WHEN** an exploration's bounds keep a branch from being taken
- **THEN** the run names the branch and the observed drawing marks its row

#### Scenario: A target missed
- **WHEN** an exploration names a transition as its target and its bounds never take it
- **THEN** the exploration fails, naming the transition
