## ADDED Requirements
### Requirement: A cache set on the shared backend
The system SHALL provide a crate, `longshore_cache`, re-exported by `longshore` as `cache`, whose `Cache` set is written against the `Io` trait, does no I/O itself, and is planned and driven as `longshore_tcp`'s `Net` and `longshore_file`'s `Files` are, so that it shares one backend and one thread with them and with the S3 store.

#### Scenario: One ring for all of it
- **WHEN** a `Cache`, the `Files` of its disk tier and the stores of its origins are planned onto one `Limits`
- **THEN** they run on one backend and one thread, each taking only the completions of its own range of tokens

#### Scenario: The same on every backend
- **WHEN** the cache's checks run on `UringIo`, `PosixIo` and `SimIo`
- **THEN** each request ends with the same outcome on each

### Requirement: Planned at build
The system SHALL size every table of a `Cache` when it is planned and built (chunks of each tier, paths, blocks, fills in flight, connections, requests waiting), allocate nothing after that, and refuse or evict at a bound, never grow.

#### Scenario: Nothing allocated after build
- **WHEN** a cache serves hits, fills misses, demotes, promotes and evicts under the allocation guard
- **THEN** no allocation happens after `Cache::new`, outside a TLS handshake

#### Scenario: A plan that does not fit
- **WHEN** a plan asks for more buffers, files or operations than `Limits` allows
- **THEN** planning returns a typed error naming what does not fit, and nothing is built

### Requirement: Blocks in chunks of one size
The system SHALL cache an object version as blocks of one size fixed at build (a power of two from 64 KiB to 16 MiB, 1 MiB unless set), block `k` being bytes `[k·B, (k+1)·B)` of the version, each block in one chunk of that size, any free chunk serving any block.

#### Scenario: A read inside a block
- **WHEN** a request asks for 100 bytes that lie inside one block
- **THEN** that one block is fetched whole if it is not held, and the 100 bytes are served from its chunk

#### Scenario: The last block
- **WHEN** an object's size is not a multiple of the block size
- **THEN** its last block holds the remaining bytes, takes one chunk, and is served with its true length

#### Scenario: A full tier does not fragment
- **WHEN** a tier is full and one block is evicted
- **THEN** the chunk it leaves holds the next block, whatever object that block belongs to

### Requirement: The memory tier is registered memory
The system SHALL keep the memory tier in the block-aligned class of the backend's buffer pool, so that the chunk a block was fetched into is the buffer a hit is sent from and the buffer a write to the disk tier is taken from.

#### Scenario: No copy of a body
- **WHEN** a block is fetched, served to a client and later written to the disk tier
- **THEN** its bytes are never copied by the cache between those three

### Requirement: Versions that cannot be confused
The system SHALL treat an object at one ETag as one version, give each version a number that is never issued again, key every block by its version's number, and never cache an object the origin gives no ETag for.

#### Scenario: A new ETag
- **WHEN** the origin reports a different ETag for a path the cache knows
- **THEN** the path gets a new version number, and no block of the old version is served for the path again

#### Scenario: An old lookup after a change
- **WHEN** a request looked a path up, the path changed, and the old version's chunks were reused
- **THEN** the request is refused the reused chunks and starts over, and never receives another object's bytes

#### Scenario: No ETag
- **WHEN** the origin answers for an object without an ETag
- **THEN** the object is relayed and not cached

### Requirement: Exclusive tiers and a fixed index
The system SHALL hold each cached block in exactly one tier, named by an index of fixed capacity that maps a path to its version, ETag and size and a block to its chunk, and SHALL keep the index and the tiers in agreement after every operation.

#### Scenario: Agreement at rest
- **WHEN** no operation is in flight
- **THEN** every block entry names a chunk owned by that block, every owned chunk is named by one entry, and the free count of each tier is the number of its unowned chunks

#### Scenario: The path table is full
- **WHEN** a new path is met and the path table has no room
- **THEN** a path with no block in memory is forgotten to make room, or the request is relayed uncached if there is none

### Requirement: Chunks held while in use
The system SHALL keep a chunk from being freed or reused while a send reads it, a fill or a disk read writes it, or a disk write reads it, and SHALL free it only when the last of these has completed.

#### Scenario: Evicted while being sent
- **WHEN** a block is evicted while a zero-copy send of its chunk has not had its last completion
- **THEN** the send carries the block's bytes, and the chunk is free only after that completion

#### Scenario: A connection closed mid-send
- **WHEN** a client's connection closes while chunks are held for it
- **THEN** every hold of that connection is released exactly once

### Requirement: Eviction by a replaceable policy
The system SHALL evict at insertion, in batches, by a `Placement` policy the builder of a cache can replace, which is told of every hit and decides where a fetched block goes (memory, disk or nowhere), whether a block hit on disk moves to memory, and which chunks of each tier are victims; the default SHALL be CLOCK a tier, moving a memory victim to disk only if it was hit since it was fetched.

#### Scenario: A full memory tier
- **WHEN** a block is to enter a full memory tier
- **THEN** a batch of the policy's victims is first moved to disk or dropped, and the block enters

#### Scenario: No room is found
- **WHEN** every chunk the policy names is held
- **THEN** the block is served to its request and not cached

#### Scenario: A scan read once
- **WHEN** blocks are fetched, served once and evicted from memory without another hit
- **THEN** the default policy drops them and writes none to disk

### Requirement: A disk tier of direct I/O
The system SHALL keep the disk tier in cache files opened for direct I/O through `longshore_file`, one file a drive, with chunks striped over the files by chunk number, written off the request path in bounded batches and read with one read a block.

#### Scenario: Adjacent blocks on several drives
- **WHEN** blocks fetched together are demoted to a tier of three drives and later read by one request
- **THEN** the reads go to all three drives at once

#### Scenario: A failed write
- **WHEN** a write of a block to the disk tier fails or is short
- **THEN** the block is dropped, its chunk is free, and no entry names it

#### Scenario: A failed read
- **WHEN** a read of a block from the disk tier fails
- **THEN** the block's entry is removed and the block is fetched from the origin for the request

### Requirement: The disk tier survives a restart of the process
The system SHALL, when a log file is configured, keep the disk half of the index in a log appended without sync, so that a cache built on the same files after the process ended finds the blocks it had written, and SHALL start the disk tier cold after a reboot or when the log does not check.

#### Scenario: A restart
- **WHEN** a cache is dropped or its process is killed and a cache is built on the same files in the same boot
- **THEN** the blocks whose writes had completed and been logged are hits, and every byte served from them is the object's

#### Scenario: The log never names bytes that are not there
- **WHEN** the process is killed at any point of a batch of writes
- **THEN** replay names no chunk whose block was not wholly written, and no chunk that was written again for another block

#### Scenario: A damaged or foreign log
- **WHEN** a record fails its checksum, a field is out of range, the files are not the ones the log was written for, or the machine was rebooted
- **THEN** replay stops at the last good record, or the tier starts cold, and nothing wrong is served

### Requirement: Counters
The system SHALL count, without allocating, hits a tier, misses, fills started, raced and failed, evictions and demotions, relays, refusals by cause and bytes served, and make the counts readable by the program that drives the cache.

#### Scenario: A hit and a miss
- **WHEN** one request is served from memory and another is filled from the origin
- **THEN** the memory-hit count and the miss count each rise by the blocks involved
