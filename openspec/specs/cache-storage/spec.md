# cache-storage Specification

## Purpose
The cache's store (`longshore_s3_cache`): fixed tables of paths and
blocks, a memory tier over aligned chunks and a disk tier over direct
I/O with a CRC-32C a block, a replaceable placement policy, a log that
is replayed after a kill, and a save at a planned stop.
> **Addendum, 2026-12-22:** it was decided to remove the experimental S3
> cache (carverauto/longshore#105, change `remove-s3-cache`). It was buggy
> and never used. The code is gone; this specification is kept for history
> only and describes nothing in the repository.

## Requirements
### Requirement: A cache set on the shared backend
The system SHALL provide a crate, `longshore_s3_cache`, neither published nor re-exported by `longshore` until it is done, whose `Cache` set is written against the `Io` trait, does no I/O itself, and is planned and driven as `longshore_tcp`'s `Net` and `longshore_file`'s `Files` are, so that it shares one backend and one thread with them and with the S3 store.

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

#### Scenario: Room ahead of a fill
- **WHEN** a cache has a disk tier, and its free memory chunks and the victims on their way to disk together are fewer than a batch
- **THEN** the next batch of victims is evicted then, so that a fill finds a free chunk without waiting for a write

#### Scenario: A scan read once
- **WHEN** blocks are fetched, served once and evicted from memory without another hit
- **THEN** the default policy drops them and writes none to disk

### Requirement: A disk tier of direct I/O
The system SHALL keep the disk tier in cache files opened for direct I/O through `longshore_file`, one file a drive, reserved when the tier is opened, with chunks striped over the files by chunk number, written off the request path with a bounded number of writes in flight and read with one read a block; and SHALL check the bytes of every block it reads from a drive against a CRC-32C taken when they were written, so that no fault of a drive is served.

#### Scenario: Adjacent blocks on several drives
- **WHEN** blocks fetched together are demoted to a tier of three drives and later read by one request
- **THEN** the reads go to all three drives at once

#### Scenario: A failed write
- **WHEN** a write of a block to the disk tier fails or is short
- **THEN** the block is dropped, its chunk is free, and no entry names it

#### Scenario: A failed read
- **WHEN** a read of a block from the disk tier fails
- **THEN** the block's entry is removed and the block is fetched from the origin for the request

#### Scenario: Bytes that are not the block's
- **WHEN** a write was torn, lost or misdirected without an error, or a drive returns bytes with a flipped bit
- **THEN** the read of that block does not check, the block's entry is removed, and the block is fetched from the origin: the bytes are served to nobody

#### Scenario: A drive busy with writes
- **WHEN** more memory victims are sent to disk than the tier writes at once
- **THEN** those beyond the bound are dropped, and no fill waits for a drive

#### Scenario: A file that cannot be had
- **WHEN** a cache file cannot be opened or its bytes reserved
- **THEN** the disk tier is off, every file it opened is closed, the cache is told why, and it serves from its memory tier alone

#### Scenario: Dropped while it is read
- **WHEN** a block on disk is evicted, or its object changes, while a read of it is in flight
- **THEN** the read gives nothing, and the block's disk chunk takes no other block until that read has ended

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

#### Scenario: Files another start wrote
- **WHEN** a cache is built on cache files that a start with another log, or with none it took back, has written since the log was written
- **THEN** the log is not taken back: each cache file starts with the name of the start that claimed it, a start that takes no log back claims its files before it writes a chunk, and a log names the start whose files it is of

#### Scenario: Killed while it starts
- **WHEN** the process is killed at any point while a cache takes a log back and writes its own
- **THEN** the next start finds a log that is whole and true, the old one or the new, and loses no block the old one held

#### Scenario: A start whose tier goes off
- **WHEN** an operation fails while a cache takes a log back or writes its own, so that the disk tier is off
- **THEN** the log it found stays in its place: its own, unfinished, is not renamed over it, the tier stays off, and the next start in that boot loses no block the old log held

#### Scenario: An object that went and came again
- **WHEN** an object was forgotten with all its blocks freed and learned again, and the log is taken back
- **THEN** the log is taken back whole, whichever place in the path table the object came into the second time

#### Scenario: Nothing learned before the log is taken back
- **WHEN** a cache that keeps a log is asked about an object before its disk tier is ready or off
- **THEN** it learns nothing and caches nothing: what the log holds is known first

#### Scenario: A log that has grown
- **WHEN** the log has grown past the bound the cache is configured with while the cache runs
- **THEN** the cache writes a new log that holds only what the disk tier keeps and puts it in the old one's place; the next rewrite is due when that log has grown to twice its length, and past the bound; and a bound of nothing means the log is never rewritten

#### Scenario: Nothing waits for a rewrite
- **WHEN** blocks are read from the disk tier, written to it and dropped from it while its log is rewritten
- **THEN** each read and each write ends when it would have ended with no rewrite under way, and a chunk is free again as soon: the log in use hears everything as before, and the new one is written beside it

#### Scenario: Killed while the log is rewritten
- **WHEN** the process is killed at any point of a rewrite
- **THEN** the next start finds the old log or the new, each whole and true, and loses no block either held: the new log is put in place only when it says of every chunk what the old one says, and from before the rename is begun a chunk is written again only when both have been told it is free

#### Scenario: A step of a rewrite fails
- **WHEN** the new log cannot be made, written or renamed
- **THEN** the log that had grown stays in use and the tier goes on as before; the rewrite is counted as given up, and tried again when the log has grown some more

#### Scenario: A write fails while the rename is in flight
- **WHEN** an append to the old log or to the new one fails while the rename of the new over the old has not ended
- **THEN** no chunk is freed until the rename has ended; then the failure counts only if it was on the log that is in place: the tier goes on with the new log if the old one failed and the rename ended well, with the old one if the new one failed and the rename did not, and takes no more blocks otherwise

#### Scenario: A planned stop while the log is rewritten
- **WHEN** a cache is told to stop while its log is being rewritten
- **THEN** the stop writes its blocks meanwhile, and syncs and marks when the rewrite has ended or been given up: the mark is in the log that is in place

#### Scenario: A log that cannot be appended to
- **WHEN** an append to the log fails while the cache runs
- **THEN** the disk tier gives back the blocks it keeps and takes no more, no chunk the log names is written again, and the cache is told why

### Requirement: The memory tier is saved at a planned stop
The system SHALL offer a setting, off unless set, under which a cache that is told to stop writes the blocks of its memory tier to the disk tier before it reports itself stopped: after it has stopped accepting requests and the answers in flight have ended, in the order the placement policy gives (the default: most recently hit first), in the disk tier's own batches with the disk tier's own log records, within a time bound the cache is configured with. With the setting on, the disk tier SHALL at all times keep free as many chunks as the memory tier holds blocks, so that a stop never has to choose what to drop, and a plan whose disk tier has fewer chunks than its memory tier SHALL be refused.

#### Scenario: A planned stop
- **WHEN** a cache with the setting on is told to stop while its memory tier holds blocks
- **THEN** every such block is written to the disk tier and logged before the cache reports itself stopped, and no request is served from a block while it is being moved

#### Scenario: Room is always there
- **WHEN** blocks are filled into memory with the setting on
- **THEN** disk victims are dropped as needed so that the blocks cached, in both tiers together, never number more than the disk tier's chunks: every block in memory has a chunk on disk to go to, once the writes and the freeings in flight have ended

#### Scenario: No victim is given up
- **WHEN** one more block would be one too many and the policy gives up no block on disk
- **THEN** the block is served and not cached, and nothing that was cached is dropped

#### Scenario: A block that moves between the tiers
- **WHEN** a block is written to disk as a victim, or read back and moved to memory
- **THEN** no block is dropped to make room for it: as many are cached as before

#### Scenario: The bound passes first
- **WHEN** the time bound passes before every block is written
- **THEN** the cache reports itself stopped with what was written and logged kept, the most recently hit blocks among it, and nothing half-written named

#### Scenario: Killed in the middle of the save
- **WHEN** the process is killed at any point of the save
- **THEN** a cache built on the same files finds the blocks whose writes had completed and been logged, and serves no byte of any other

#### Scenario: A fill in flight at the stop
- **WHEN** a block is being fetched when the cache is told to stop
- **THEN** it is saved if its fetch ends well before the save reaches it, and dropped otherwise; a block not wholly fetched is never saved

#### Scenario: The setting off
- **WHEN** a cache with the setting off is told to stop
- **THEN** it stops without writing its memory tier, which starts empty at the next start

#### Scenario: Nothing in memory
- **WHEN** a cache is told to stop while its memory tier holds no block, whether or not a chunk of the disk tier is free
- **THEN** the stop writes nothing, syncs and marks, and reports itself stopped

#### Scenario: A sync or the mark fails
- **WHEN** a sync of a cache file, of the log or of a directory fails during the stop, or the mark cannot be appended
- **THEN** the stop ends with no mark, the cache is told why, and the files are as a kill at that point would leave them: taken back within the boot, cold after a reboot

#### Scenario: Nothing after the mark
- **WHEN** the stop has ended and objects are still forgotten or blocks evicted before the process exits
- **THEN** nothing is written, to a chunk or to the log: the log ends in its mark, and the next start has what it named

#### Scenario: A disk tier too small for it
- **WHEN** a cache is planned with the setting on and a disk tier of fewer chunks than its memory tier, or one that keeps no log to find the saved blocks by
- **THEN** the plan is refused with a typed error

### Requirement: Saved blocks are restored at the next start
The system SHALL, at a start that takes the log back, serve at once from the blocks a stop saved, as hits on the disk tier, and move them back into the memory tier both when they are hit and in the background, in the order they were saved, at a lower priority than any request and within a bound on moves in flight, until the memory tier holds what it held or is as full as a start fills it: the chunks a fill may want are left free.

#### Scenario: Serving does not wait for the restore
- **WHEN** a cache starts on files a planned stop left
- **THEN** it accepts requests as soon as the log is replayed, and a request for a saved block is a hit served with one disk read

#### Scenario: Back in memory
- **WHEN** the background restore has run with no request competing
- **THEN** the blocks that were in memory at the stop are in memory again, the most recently hit first, up to the chunks left free for fills, and the disk chunks they left are free; the rest stay on disk and move back when they are hit

#### Scenario: Requests come first
- **WHEN** requests and the background restore want the drives at once
- **THEN** the requests' reads are submitted first: the restore begins a read of its own only while fewer than half the reads the tier makes at once are in flight

#### Scenario: A request for a block the restore is reading
- **WHEN** a request asks for a saved block while the restore's read of it is in flight
- **THEN** that read is the request's too: the block is read once, the request is told when it ends, and the block is in memory

#### Scenario: Killed while blocks are brought back
- **WHEN** the process is killed while the restore runs and a cache is built on the same files in the same boot
- **THEN** the blocks not yet brought back are brought back, in their order; those that were back in memory went with the process, like any block in memory at a kill

#### Scenario: A stop after a start that brought blocks back
- **WHEN** a cache that started on a planned stop's files is itself stopped as planned
- **THEN** the next start brings back what the later stop saved, in the later stop's order; a block the earlier stop saved that was still on disk is a block on disk like any other

#### Scenario: A stop that begins while blocks are brought back
- **WHEN** a planned stop begins while the restore runs
- **THEN** the restore ends: no more blocks are moved to memory, the reads in flight end and their blocks stay on disk, and the stop saves what is in memory

#### Scenario: No room kept for a save
- **WHEN** a cache planned with the setting off starts on files a planned stop left
- **THEN** it takes the saved blocks back as blocks of its disk tier and moves none to memory on its own

#### Scenario: A restored block under a mode that asks
- **WHEN** a saved block belongs to a prefix whose mode confirms a path after a restart
- **THEN** it is confirmed with the origin before its first hit, like any block kept from an earlier run

#### Scenario: Another version of the program
- **WHEN** a newer version of the program starts on files an older one left
- **THEN** it takes the log back if it reads that format, and otherwise starts cold; it never guesses

### Requirement: A planned stop survives a reboot
The system SHALL end a planned stop by syncing the cache files, the log and the directory each of them lies in, and then appending a mark to the log and syncing it; SHALL take back after a reboot a log that ends in that mark, with nothing behind it; SHALL, at the start that takes a marked log back, write no chunk before its own log is in the marked one's place and the directory that log lies in is synced; and SHALL, at a start that takes no log back, write its name into each cache file and sync it before it writes a chunk.

#### Scenario: A reboot after a planned stop
- **WHEN** a cache is stopped as planned, its machine is rebooted and a cache is built on the same files
- **THEN** the disk tier and the saved memory tier are found as the stop left them

#### Scenario: A crash after the next start
- **WHEN** a cache has started on a marked log and its machine then crashes
- **THEN** the next start finds that start's own log, with no mark, and starts cold, and never serves a chunk written since under the block the marked log named for it

#### Scenario: Power lost during the start that takes a marked log back
- **WHEN** power is lost at any point of the start that takes a marked log back
- **THEN** the start after it finds every block the stop saved, each as itself, or none: the marked log is in place and no chunk was written, or the start's own log is in place for good

#### Scenario: A kill after the next start
- **WHEN** a cache has started on a marked log and its process is then killed, and a cache is built on the same files in the same boot
- **THEN** the log is taken back as that start left it

#### Scenario: Killed before its own log is in place
- **WHEN** a cache starts after a reboot on a marked log and is killed before its own log is in the old one's place, and a cache is built on the same files, in that boot or after another reboot
- **THEN** the marked log is taken back, every block of it: no chunk has been written since the mark while that log is the one in place

#### Scenario: A marked log of files another start has written since
- **WHEN** the start after a planned stop cannot read the log, starts cold and writes chunks, and power is then lost so that the marked log is found again
- **THEN** the log is not taken back: the cold start's name was synced into each cache file before it wrote a chunk, and the log names another

#### Scenario: A start that fails
- **WHEN** an operation of the start after a planned stop fails so that the disk tier is off
- **THEN** no chunk was written, the store comes to rest, and the start after it finds every block the stop saved or starts cold

#### Scenario: A stop that was not planned
- **WHEN** a process is killed, or its machine crashes, without a planned stop
- **THEN** the rule of the log without sync holds: warm within the boot, cold after a reboot

### Requirement: Counters
The system SHALL count, without allocating, hits a tier, misses, fills started, raced and failed, evictions and demotions, relays, refusals by cause and bytes served, and make the counts readable by the program that drives the cache.

#### Scenario: A hit and a miss
- **WHEN** one request is served from memory and another is filled from the origin
- **THEN** the memory-hit count and the miss count each rise by the blocks involved

#### Scenario: A read from a drive, by how it ended
- **WHEN** a read of the disk tier ends
- **THEN** exactly one count rises: the block's bytes given, the read failed, the bytes not the ones written, or the block dropped while it was read; and bytes that were not the ones written are counted apart from a read that failed, so that a drive that returns wrong bytes can be told from one that returns errors

#### Scenario: A log rewritten, or not
- **WHEN** a rewrite of the disk tier's log ends
- **THEN** exactly one count rises: rewritten, or given up

#### Scenario: A victim, by what became of it
- **WHEN** a block leaves the memory tier as a victim
- **THEN** exactly one count rises: dropped, written to disk, or its write failed; and a block that goes because its object changed or was forgotten is counted as that, in either tier

### Requirement: The log's directory is synced when a new log takes its place
The system SHALL, when a new log of the disk tier has been renamed over the old one at a start or in a rewrite, open the directory the log lies in, sync it and close it: at a start before the disk tier is ready, and in a rewrite before the next rewrite or a planned stop begins. A step of that which fails SHALL turn the tier off at a start, and SHALL leave the log in use as it is in a rewrite. The disk tier's plan SHALL hold a file for that directory whenever the tier keeps a log.

#### Scenario: Starts in a row with no planned stop
- **WHEN** a cache that keeps a log is killed and started again many times on the same files, with no planned stop between
- **THEN** each start finds room for its new log, its tier is ready, and no log a start replaced is left on the disk

#### Scenario: A rewrite while the cache runs
- **WHEN** the log is rewritten and the new one has taken the old one's place
- **THEN** the directory the log lies in is synced before the next rewrite or a planned stop begins, and the log replaced is gone for good

#### Scenario: The directory cannot be synced after a rewrite
- **WHEN** the directory cannot be opened or synced after a rewrite
- **THEN** the new log stays the log, the tier goes on as before, and the next planned stop syncs the directory again

