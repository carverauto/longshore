# cache-consistency Specification

## Purpose
What a read through the cache (`longshore_s3_cache`) may return against
the origin's history: a mode for each prefix (`through`, `ttl`,
`validate`, and the notice of a direct write), the longest prefix
deciding, and writes relayed through the cache.
> **Addendum, 2026-12-22:** it was decided to remove the experimental S3
> cache (carverauto/longshore#105, change `remove-s3-cache`). It was buggy
> and never used. The code is gone; this specification is kept for history
> only and describes nothing in the repository.

## Requirements
### Requirement: A stated mode for each prefix
The system SHALL serve from its tiers only objects under a prefix configured with a mode (`immutable`, `through`, `ttl` with a period, or `validate`), pick the longest configured prefix that matches a key, and relay without caching every request under no configured prefix.

#### Scenario: No mode
- **WHEN** a key matches no configured prefix
- **THEN** its requests are relayed to the origin and nothing of it is cached

#### Scenario: The longest prefix
- **WHEN** `data/` is `immutable` and `data/live/` is `validate`
- **THEN** `data/live/x` is served under `validate`

### Requirement: Immutable
The system SHALL, under `immutable`, serve a path it knows without asking the origin, and document that an object rewritten in place is served as it was until a fetch of one of its uncached blocks is refused by the origin.

#### Scenario: A hit asks nothing
- **WHEN** a cached object under `immutable` is read
- **THEN** no request leaves for the origin

#### Scenario: Rewritten in place, found at a fill
- **WHEN** an object was rewritten around the cache and a block of it is fetched
- **THEN** the fetch is refused, the path is forgotten, and the read is answered from the new object

### Requirement: Through
The system SHALL, under `through`, serve as under `immutable`, and SHALL make a write relayed by the cache and the reads of its key meet in one place, where the path is forgotten or replaced by the version just written before the write is answered, so that with every writer writing through the cache a read that starts after a write was answered never returns the object as it was before that write; a shard that starts with blocks kept from an earlier run SHALL confirm each such path with the origin once before its first hit; and a notice from a client that it wrote a key directly SHALL make the owner forget the path.

#### Scenario: Read after write
- **WHEN** a PUT of a key is answered through the cache and a GET of the key follows, at any shard
- **THEN** the GET returns the bytes of that PUT or of a later one

#### Scenario: The read after a write is a hit
- **WHEN** a PUT whose body the cache could keep is answered and a GET of the key follows
- **THEN** the GET is served from the cache with the bytes of that PUT, and no request leaves for the origin

#### Scenario: After a restart
- **WHEN** a shard restarts with its disk tier kept, and a key it holds was written directly at the origin while it was down
- **THEN** the first read of the key asks the origin, finds another ETag, and is answered from the new object

#### Scenario: A client wrote directly
- **WHEN** a client that could not reach the owner wrote a key at the origin and later tells the owner so
- **THEN** the owner forgets the path, and until the notice arrives a read by another client may return the object as it was, which the documentation of the mode states

#### Scenario: A delete
- **WHEN** a DELETE is answered through the cache and a GET follows
- **THEN** the GET is answered 404

#### Scenario: A write in flight
- **WHEN** a GET arrives while a write of its key is being relayed
- **THEN** the GET is answered from the origin, and what it fetched is not kept past the write's answer

#### Scenario: A write of unknown outcome
- **WHEN** a relayed write gets no answer
- **THEN** the path is forgotten

### Requirement: Bounded staleness
The system SHALL, under `ttl`, serve a path without asking while it was confirmed within the period, and otherwise first ask the origin whether the ETag it holds is current, keeping the blocks when it is and forgetting the path when it is not, on the cache's own clock.

#### Scenario: Within the period
- **WHEN** a path was confirmed less than the period ago
- **THEN** a hit asks nothing

#### Scenario: Past the period, unchanged
- **WHEN** the period has passed and the origin confirms the ETag
- **THEN** the cached blocks are served and the period starts again

#### Scenario: After a restart
- **WHEN** a cache starts with paths kept from an earlier run under `ttl`
- **THEN** each counts as past its period, and is confirmed before its first hit

#### Scenario: Past the period, changed
- **WHEN** the period has passed and the origin reports another ETag
- **THEN** the path is forgotten and the read is answered from the new object

### Requirement: Validate
The system SHALL, under `validate`, ask the origin whether the ETag it holds is current before every hit, and document that this mode saves the transfer of the body and none of the origin's latency.

#### Scenario: Every hit asks
- **WHEN** a cached object under `validate` is read twice
- **THEN** two HEAD requests reach the origin, each answer's ETag compared with the one held, and no body is transferred from it

#### Scenario: The origin cannot be asked
- **WHEN** the conditional request fails
- **THEN** the read fails, and the cached bytes are not served on their own

### Requirement: Never a wrong or mixed answer
The system SHALL, in every mode, return for a read either bytes that were the whole content of the named range of one version of the object at the origin, or an error; never bytes of another object, never bytes of two versions in one response, and never a version the mode's promise excludes.

#### Scenario: Checked against the origin
- **WHEN** reads, writes through the cache, writes around it, evictions, restarts and faults are interleaved by the equivalence check
- **THEN** every read's answer is one the origin's history and the prefix's mode allow

#### Scenario: A change during a response
- **WHEN** an object changes while a response spanning several blocks is being filled
- **THEN** the response is ended as failed, not completed with the new version's bytes

