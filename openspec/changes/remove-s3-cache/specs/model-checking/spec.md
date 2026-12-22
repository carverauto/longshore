## ADDED Requirements
### Requirement: Readers of outside bytes mutation tested
The project SHALL mutation test, with `cargo-mutants`, the readers and
validators of bytes from outside the process that `.cargo/mutants.toml` names
(in `longshore_http_client`, `longshore_dns`, `longshore_crc`,
`longshore_tls` and `longshore_s3`), from one script,
`scripts/test-mutants.sh`. The tool (27.1 or later, the version pinned where
continuous integration installs it) SHALL be no dependency of any crate. The tests a mutant is run against
SHALL be the ordinary tests of its own crate, each mutant under a time limit.
A mutant that no test catches, and a mutant whose tests run into the time
limit, SHALL each fail the run unless the mutant is listed in
`.cargo/mutants.toml` with the reason no test can tell it from the original.

#### Scenario: A surviving mutant
- **WHEN** `cargo-mutants` changes a line of a mutated file and every test still passes
- **THEN** the run fails and names the mutant, until a test catches it or the exclusions list it with a reason

#### Scenario: A mutant that hangs
- **WHEN** a mutant makes a test run past its time limit
- **THEN** the run fails and names the mutant, until a bound in the code, an assertion in a test or a reasoned exclusion answers it

#### Scenario: Only what changed, on a pull request
- **WHEN** a pull request changes lines of a mutated file
- **THEN** the mutants of those lines are run in continuous integration, or, when they are more than its budget, a warning on the pull request says they were not

#### Scenario: Exclusions are reviewed
- **WHEN** an exclusion is added
- **THEN** it is one pattern naming one function or one kind of mutant of one function, with a comment saying why, and is not a file or a module wholesale

## REMOVED Requirements
### Requirement: Cache explored
**Reason**: The experimental S3 cache is removed: it was found buggy, never published and never used (carverauto/longshore#105).
**Migration**: None; nothing used it. Its code and specification stay in git history.
