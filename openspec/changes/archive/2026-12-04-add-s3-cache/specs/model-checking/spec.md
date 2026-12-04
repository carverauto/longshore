## ADDED Requirements
### Requirement: Cache explored
The model checker SHALL explore `longshore_s3_cache`'s `Cache` on one simulated `Io` with its disk tier, a simulated origin and clients, answering through the scripted chooser the origin's behaviour for each request (success, a stall, a server error, a short body, a wrong range, a changed ETag, a refusal), the network and disk faults, kills and restarts, and the order of completions, within stated bounds on clients, keys, blocks, chunks of each tier, fills in flight and faults. The explorations SHALL be: the tiers and index alone (fill, hit, demote, promote, evict, restart from the log, a planned stop that saves the memory tier and the start that restores it); fills (claims, the race, the cap, a changed object); serving under each consistency mode with writes through and around the cache; and a cluster of two nodes with a membership change and a relayed request. The properties SHALL be that every request ends exactly once; that every byte served is of one version of the named object that the origin held and the mode allows; that a block is fetched at most twice at a time; that no chunk is free while held, owned twice, or leaked; that the index names a chunk only if it holds that block; that replay of the log names no chunk whose block was not wholly written; and that a request refused for its signature or its prefix receives nothing of the object. Each exploration SHALL provide a digest of its state and SHALL have a deliberate bug under `--cfg longshore_mutant` that `scripts/test-explore.sh --mutants` requires it to find.

#### Scenario: A changed object during a multi-block read
- **WHEN** the origin's object changes between the fills of two blocks of one response, in any order of completions within the bounds
- **THEN** no response carries bytes of both versions, and every request ends exactly once

#### Scenario: Eviction against a send in flight
- **WHEN** a block is evicted, its chunk refilled for another block and a send of the first is still in flight, in any order within the bounds
- **THEN** the send carries the first block's bytes or the request fails, and never the second block's

#### Scenario: A kill at any point of a demotion
- **WHEN** the process is killed at each point of a batch of disk writes and their log records
- **THEN** the cache rebuilt on the same files serves only bytes of the right blocks

#### Scenario: A kill at any point of a planned stop
- **WHEN** the process is killed at each point of a stop that saves the memory tier, and at each point of the start that follows, the retraction of the mark included
- **THEN** the cache rebuilt on the same files serves only bytes of the right blocks, whether or not the machine was rebooted in between

#### Scenario: Power lost at any point of a planned stop and after it
- **WHEN** the machine loses power at each point of a stop, of the start that follows it in the same boot or the next, and of that start's writes to chunks the stop wrote, with all, none or a part of each write that was not synced left on the drive
- **THEN** every block the start after it names is there with its own bytes, and what a stop that ended left on disk the start that follows it undisturbed has

#### Scenario: A kill at any point of a rewrite of the log
- **WHEN** the store's log is rewritten several times in a run and the process is killed at each point before, in and after each rewrite
- **THEN** the store rebuilt on the same files names only blocks that are there, each with its own bytes, and the exploration reaches a kill in the middle of a rewrite and a start that takes blocks back from a log that was rewritten

#### Scenario: Through mode, write against read
- **WHEN** a write through the cache and reads of the same key are interleaved in every order within the bounds
- **THEN** no read that starts after the write was answered returns the object as it was before

#### Scenario: A membership change against a relay
- **WHEN** two nodes hold different memberships while a request is relayed
- **THEN** the read is answered correctly under its mode or with 503, never from a version the mode excludes

#### Scenario: A kill between two operations started together
- **WHEN** a block's write and an append to the log are in flight together and the process is killed
- **THEN** the exploration reaches the kill with either one done and the other not, the backend holding an operation back being one of the faults it places, since a tick of the simulator otherwise completes all that is in flight

#### Scenario: Each deliberate bug is found
- **WHEN** `scripts/test-explore.sh --mutants` builds the mutant of each cache exploration (a write to disk believed after its block was dropped, a fill without `If-Match`, a block said to the log before its write has ended, the mark of a planned stop left to stand while chunks are written again, a path not forgotten before a write is answered)
- **THEN** that exploration reports a broken property, and the run fails if it does not

#### Scenario: A failure replays
- **WHEN** an exploration of the cache fails
- **THEN** it prints the list of answers, which replays as an ordinary test
