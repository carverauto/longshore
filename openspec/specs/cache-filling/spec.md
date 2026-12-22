# cache-filling Specification

## Purpose
How the cache (`longshore_s3_cache`) fetches what it does not hold: one
claim and one fetch a block, fills checked against the origin's ETag
before a block is entered, a cap on fills with a waiting room, and a
race against a slow origin.
> **Addendum, 2026-12-22:** it was decided to remove the experimental S3
> cache (carverauto/longshore#105, change `remove-s3-cache`). It was buggy
> and never used. The code is gone; this specification is kept for history
> only and describes nothing in the repository.

## Requirements
### Requirement: A block is fetched once
The system SHALL fetch a block that no tier holds with one request to the origin however many client requests need it at that moment, the later ones waiting for the first one's fetch.

#### Scenario: Many readers of one cold block
- **WHEN** a hundred requests for the same uncached block arrive before any fetch of it ends
- **THEN** the origin receives one GET for the block, apart from a race, and all hundred are answered from its chunk

#### Scenario: A fetch that fails
- **WHEN** the one fetch of a block fails
- **THEN** every request waiting for it is answered with the origin's failure, and the next request for the block starts a new fetch

#### Scenario: Answered once, in the order they came
- **WHEN** a fetch ends with requests waiting for it
- **THEN** each of them is answered exactly once, in the order it came, and of several fetches those that ended first are answered first

#### Scenario: A request that goes away while it waits
- **WHEN** a request that waits for a fetch goes away, its connection closed, before the fetch has ended or before its answer is taken
- **THEN** it is never answered, the fetch goes on, and the others that wait are answered as before; a fetch nobody waits for any more still runs to its end

#### Scenario: No room to wait
- **WHEN** as many blocks are being fetched, or as many requests wait, as the cache is planned for
- **THEN** a request for a block that would need one more is refused with a typed error, and nothing that waits is disturbed

### Requirement: Fetched into the chunk it is served from
The system SHALL fetch a block through the S3 store on the same backend, as a ranged GET of exactly the block's bytes, into the memory chunk the block will occupy.

#### Scenario: No staging buffer
- **WHEN** a block is filled and then served
- **THEN** the buffer the store received into is the buffer the client's send reads

#### Scenario: A read of several cold blocks
- **WHEN** a request spans four uncached blocks
- **THEN** four fetches are in flight at once, within the cap, and the response's bytes go out in order as each block is whole

#### Scenario: Never written past its chunk
- **WHEN** the origin answers a fetch with more bytes than a block has
- **THEN** the fetch ends with no answer, no byte is written past the chunk, and nothing is cached; and an origin's store that would receive more than a block is refused a fetch before anything is sent

### Requirement: Every fetch names the version
The system SHALL send each fetch of a block of a known version with `If-Match` on that version's ETag, and on a refusal SHALL forget the path, serve no block of the old version for it again, and answer the request from the object as it now is.

#### Scenario: The object changed behind the cache
- **WHEN** a fetch is answered 412
- **THEN** the path is forgotten, the request is restarted against the origin's current version, and no response mixes bytes of two versions

#### Scenario: A path met for the first time
- **WHEN** a request names a path the cache does not know
- **THEN** the cache learns the ETag and size from the origin, with one HEAD however many requests name the path at that moment, before it fetches or caches any block of it

#### Scenario: An origin that does not heed the precondition
- **WHEN** a fetch is answered with a success that carries another ETag than the one it named
- **THEN** nothing is cached from that answer and the path is forgotten, as on a 412

#### Scenario: A version the cache has left
- **WHEN** a fetch of one version ends, well or refused, after the cache has learned another version of the path
- **THEN** nothing is entered under either version, what the cache knows of the path stays, and the requests that waited start over

#### Scenario: The object is gone
- **WHEN** the origin answers 404 for a path
- **THEN** the client is answered 404 and the path is forgotten

### Requirement: Checked before it is cached
The system SHALL enter a fetched block in the index only when the origin's answer is a success for exactly the range asked and of the block's length, and when the origin's checksum, where the answer carries one that covers the bytes fetched, matches; and SHALL never run a block through a cryptographic hash.

#### Scenario: A short body
- **WHEN** a fetch ends with fewer bytes than the block has
- **THEN** nothing is cached and the waiting requests are answered with an error

#### Scenario: The wrong range
- **WHEN** the origin answers a ranged fetch with the whole object or another range
- **THEN** nothing is cached from that answer

#### Scenario: A whole object in one block
- **WHEN** an object fits one block
- **THEN** it is asked for without a range, so that the origin returns its CRC-64/NVME, and the block is cached only if the bytes match it

#### Scenario: A block the store does not keep
- **WHEN** a fetch ends well and the store takes no block, as when it is stopping
- **THEN** the waiting requests are told so, apart from every failure of the origin, and nothing is cached

### Requirement: A slow fetch is raced once
The system SHALL start one second fetch of a block whose first fetch has run longer than a delay the cache chooses from its own recent fill times (the p90 of the latest 64, and 500 ms until 64 were seen), cache the first to end well, and release the other's chunk when it ends.

#### Scenario: A straggler
- **WHEN** a fetch is still running at the delay
- **THEN** a second fetch of the same block starts, and the requests are answered by whichever ends first

#### Scenario: Never more than two
- **WHEN** both fetches of a block are slow
- **THEN** no third is started

#### Scenario: The first fails while the second runs
- **WHEN** one of the two fetches of a block ends with no block while the other is still running
- **THEN** the requests wait for the other, and are told its outcome; unless the one that ended said the object changed or is gone, which answers them at once

#### Scenario: The one that lost
- **WHEN** one fetch of two has answered the requests and the other ends
- **THEN** its chunk is released, a block it brings is cached already, and nobody is answered a second time

#### Scenario: Second fetches are bounded too
- **WHEN** as many second fetches are in flight as the cache is planned for, a fetch that lost its race and has not ended among them
- **THEN** no further block is raced until one of them ends

#### Scenario: No chunk for a second fetch
- **WHEN** a fetch is due to be raced and the cache has no chunk for a second fetch, or the path is no longer at the version
- **THEN** it is not raced, and runs on alone

#### Scenario: The delay is the cache's
- **WHEN** the origin suggests a retry time or sends none
- **THEN** the delay is computed from the cache's own measurements only

### Requirement: Fetches in flight are capped
The system SHALL bound the fetches in flight to a number set at build, make a block that would exceed it wait in arrival order, and let a raced second fetch go beside the bound.

#### Scenario: A burst of misses
- **WHEN** more blocks miss at once than the bound allows
- **THEN** the bound's number are in flight, the rest start as others end, in the order they arrived

#### Scenario: Waiting room is bounded too
- **WHEN** the blocks waiting reach the number planned for
- **THEN** further requests that would wait are answered 503 with a retry hint

#### Scenario: None overtakes
- **WHEN** a block misses while others wait and a fetch in flight has just ended
- **THEN** it waits behind those that came before it

#### Scenario: A block that waits is fetched once
- **WHEN** further requests need a block that waits its turn
- **THEN** they wait with it, take no room of their own, and are answered by its one fetch

#### Scenario: Its turn comes too late
- **WHEN** a block's turn comes and the path is no longer at the version it was asked at, or the cache has no chunk for it
- **THEN** the origin is asked nothing for it, and its requests are told so and start over or are served uncached

#### Scenario: Paths wait like blocks
- **WHEN** a path the cache does not know is named while the bound's number of fetches are in flight
- **THEN** the question to the origin waits its turn like a block, and counts in the bound when it is asked

