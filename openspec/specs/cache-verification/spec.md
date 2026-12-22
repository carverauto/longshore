# cache-verification Specification

## Purpose
How the cache (`longshore_s3_cache`) is checked: simulation with network
and drive faults, equivalence against the origin's history,
transparency against the origin directly, explorations with a
deliberate bug each, loom models, fuzz targets, mutation runs and
real-kernel self-checks.
> **Addendum, 2026-12-22:** it was decided to remove the experimental S3
> cache (carverauto/longshore#105, change `remove-s3-cache`). It was buggy
> and never used. The code is gone; this specification is kept for history
> only and describes nothing in the repository.

## Requirements
### Requirement: Four checks from the first commit
The cache SHALL be built under four checks that exist before the code they check: deterministic simulation with injected faults, exhaustive exploration of its state machines with `ultrastate_sweep`, concurrency model checking with loom of everything more than one thread touches, and mutation testing with `cargo-mutants`. Each group of `tasks.md` SHALL add its code together with its part of all four, and SHALL not be marked done while any of them fails for that code.

#### Scenario: The harness comes first
- **WHEN** the crate `longshore_s3_cache` is created
- **THEN** its simulator rig, its first exploration, its loom test target and its mutation run exist and pass in continuous integration before any tier, fill or request code is merged

#### Scenario: A group is closed
- **WHEN** a group of tasks is marked done
- **THEN** the simulation tests, the explorations with their deliberate bugs, the loom models and the mutation run all pass for the code that group added

### Requirement: Simulation with faults
Every path of the cache SHALL run on `SimIo` with a simulated origin, clients, a resolver and the simulated disk, under seeded network faults (resets, short writes, partial reads, flipped bits, delays), every disk fault rate and placed fault, power loss and process kills, with a trace hash for each path, the check at rest after every step, and the allocation guard sealed after build.

#### Scenario: A failing seed replays
- **WHEN** a seeded run fails
- **THEN** the same seed fails the same way, step for step

#### Scenario: An origin that misbehaves
- **WHEN** a seeded run sends requests for paths and blocks through the fills while the simulated origin stalls, resets, cuts bodies short, answers with other ranges and with statuses, and has its objects stored anew and erased, on a quiet network and on one with faults
- **THEN** each request that stays is answered exactly once and none that left, every block the store holds is the bytes of the object its version names, the books of fills and store agree after every call, and at the end nothing is in flight and no chunk is kept

#### Scenario: A path replays
- **WHEN** a path of a fill is run again, or a campaign with the same seed
- **THEN** the backend's trace hash, the time and the answers are the same, and no two paths give the same hash but those that differ only in the bytes of a body, which their answers tell apart

#### Scenario: The check at rest
- **WHEN** any step of a simulation test ends with no operation in flight
- **THEN** the index and both tiers agree, no chunk is leaked or doubly owned, and every hold has an owner

#### Scenario: Lives that end every way
- **WHEN** a seeded run takes a store through many lives on the same drives, each ended by a planned stop, a stop cut short, a kill or a power loss and followed by a start in the same boot or the next that may itself be cut short, on drives that work and on drives with every fault at a rate
- **THEN** no block is ever given with bytes that are not its own, the books agree after every step, and on drives that work every block a start names is there and every block a stop that ended left on disk the start after it has

#### Scenario: Every point of a stop and of the start after it
- **WHEN** power is lost, the process is killed, or an operation fails at each point in turn of a planned stop, of the mark, and of the start that takes the mark back, across a reboot and within one boot
- **THEN** the start that follows finds what the rules of the log and the mark say it finds, each block as itself, and the store comes to rest

#### Scenario: A rewrite of the log, step by step
- **WHEN** a store rewrites its log under load and each operation of the run fails in turn, or the process is killed at each tick of the rewrite
- **THEN** the store comes to rest, the next start has every block that was on disk before the rewrite began, each as itself, and a store that rewrites its log does the same work tick for tick as one that does not

#### Scenario: Equivalence with the origin
- **WHEN** the equivalence fuzzer interleaves reads, writes through and around the cache, evictions, restarts and faults
- **THEN** every read's answer is one the origin's history and the prefix's mode allow

### Requirement: Concurrency model checked with loom
Every piece of state that more than one thread can reach (the membership a node's shards share, the stop signal and shutdown of `longshore-cached`, counters read from outside a shard's thread, the client's shard map, its fallback hand-offs and its table of keys written directly) SHALL use the `sync` shim that `--cfg longshore_model` swaps for loom's, and SHALL have a loom model, run by `scripts/test-model.sh`, whose history is one a sequential specification can give; and a `Cache` SHALL be neither `Send` nor `Sync`, checked at compile time, so that nothing else can come to be shared.

#### Scenario: Counts read while they are posted
- **WHEN** a shard posts its counts while other threads read them, in every interleaving within the model's bounds
- **THEN** each read gives the counts of one post, whole, never some of one post and some of the next; a reader's reads never go back to an earlier post; a reader ordered after a post sees it; and posting takes no lock and never waits

#### Scenario: A membership change during requests
- **WHEN** one thread publishes a new membership while shard threads read it, in every interleaving within the model's bounds
- **THEN** each shard sees the old membership or the new one whole, never a mixture, and no reader blocks a shard's thread

#### Scenario: Shutdown with work in flight
- **WHEN** the stop signal races with requests arriving and completing
- **THEN** every shard stops exactly once, no request is both refused and served, and no thread is left parked

#### Scenario: A fallback racing an answer
- **WHEN** the client's deadline for a shard passes as the shard's answer arrives
- **THEN** the caller receives exactly one result, and a write is never sent to both by the client on its own

#### Scenario: Nothing shared by accident
- **WHEN** code tries to move or share a `Cache` across threads
- **THEN** it does not compile

### Requirement: Mutation tested with cargo-mutants
The crates this change adds (`longshore_s3_cache`, `longshore-cached`) and the code it adds to `longshore_s3` (SigV4 verification, routing and fallback) SHALL be mutation tested with `cargo-mutants` (27.1 or later, the version pinned where continuous integration installs it), a development tool and no dependency of any crate, from one script, `scripts/test-mutants.sh`, configured in `.cargo/mutants.toml`: on every pull request for the lines the pull request changes, and in full before a group of tasks is closed. The tests a mutant is run against SHALL be the ordinary tests of the mutated crate with its simulator (unit, simulation, property and contract tests), each mutant under a time limit. A mutant that no test catches, and a mutant whose tests run into the time limit, SHALL each fail the run unless the mutant is listed in `.cargo/mutants.toml` with the reason it cannot change behaviour. No source file SHALL carry an attribute or a dependency for the tool's sake.

#### Scenario: A surviving mutant
- **WHEN** `cargo-mutants` changes a line of the cache and every test still passes
- **THEN** the run fails and names the mutant, until a test catches it or the exclusions list it with a reason

#### Scenario: A mutant that hangs
- **WHEN** a mutant makes a test run past its time limit
- **THEN** the run fails and names the mutant, until a bound in the code or an assertion in a test turns the hang into a failure

#### Scenario: A mutant that does not build
- **WHEN** a mutant does not compile
- **THEN** it counts neither as caught nor as surviving

#### Scenario: Only what changed, on a pull request
- **WHEN** a pull request changes cache code
- **THEN** the mutants of the changed lines are run in continuous integration, within its time limit

#### Scenario: The full run
- **WHEN** a group of tasks is to be closed
- **THEN** the full run over the cache's code has no surviving mutant outside the exclusions, and its summary is recorded with the group

#### Scenario: Exclusions are reviewed
- **WHEN** an exclusion is added
- **THEN** it is one pattern in `.cargo/mutants.toml` naming one function or one kind of mutant of one function, with a comment saying why no test can tell the mutant from the original (a counter read by no property, a diagnostic string), and is not a file or a module wholesale

#### Scenario: Nothing of the tool in the code or the tree
- **WHEN** the cache's crates are built or published
- **THEN** no manifest names `cargo-mutants` or a crate of its, no source carries a skip attribute, and the tool's output directory is ignored by git

#### Scenario: The checks that matter are themselves mutated
- **WHEN** the comparison of a signature, the generation check of a chunk, the `If-Match` on a fill or the mode check before a hit is mutated
- **THEN** a test fails for each

