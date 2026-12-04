## Context
`openspec/notes/s3-cache/s3-cache-draft.md` evaluates the idea, reads T4
(`../t4`) for what to keep, and models the latency. This document turns it
into a design on the crates as they are now, after reading
`longshore_common` and `longshore_s3`. What the reading found decides most
of it, so it comes first.

### What the crates already give

| Need of a cache | What is there | Where |
|---|---|---|
| A chunk that a socket sends from and a direct write takes | the block-aligned class of the pool, registered once in ranges of 1 GiB at most | `Limits::with_aligned_buffers`, `Limits::aligned` |
| A chunk that stays until its last reader is done, and can never be reached through an old name | hold counts and generations per buffer | `longshore_common::io::extents::Extents` |
| A hit without a copy | `Op::SendZc`: first completion when the bytes are taken, last when the kernel no longer reads the buffer | `longshore_common::io::Op` |
| A fill without a copy | the store fetches a range into a buffer the caller names, with `If-Match` on an ETag | `S3::get(.., range, &Expect, into, limit)` |
| A report of what the origin answered | status, ETag, length, `Content-Range`, checksums, never filled in from what was asked | `longshore_s3::report` |
| The disk tier | files opened for direct I/O, whole transfers, ordered sequences, alignment checked before submission | `longshore_file::Files` |
| Several state machines on one ring | each planned on the `Limits` the one before returned, each with a range of tokens, completions routed by `on_completion -> bool` | `Config::plan`, `FileConfig::plan`, `io::turn::Turn` |
| Accepting and receiving | armed accept, armed receive from the buffer ring, `SO_REUSEPORT`, Unix-domain sockets, zero-copy receive on Linux 7.0 | specs `server-networking`, `tcp-zero-copy-receive` |
| Parsing a request | `parse_request`, `Fields::header`, in place, no allocation | `longshore_http_client::head` |
| Signing | `sigv4::signature(req, scope)` over the head | `longshore_s3::sigv4` |
| Messages between cores | bounded `Copy` mailboxes woken through the ring | `longshore_mailbox` |
| Testing | the simulator with network and disk faults and power loss, `alloc_guard`, the stateright explorer | specs `simulated-disk`, `model-checking` |

### What the reading rules out or changes

- **A fetch lands whole, in one buffer.** `S3::get` completes when the
  response is in; nothing is handed over while it arrives. So a fill is one
  GET a block, into the block's chunk, and a miss answers a block when that
  block is whole. The draft's "bytes sent on as they arrive" and T4's GETs
  of 4 MiB over several blocks both need the store to receive one response
  into several buffers and to report progress. That is a change to the
  store, left out here (Later).
- **A store is one bucket at one host.** `s3::Config` names one host and
  one bucket. A shard therefore holds one store for each origin it is
  configured with.
- **A socket and a registered buffer belong to one ring.** A core cannot
  send from another core's chunk, nor on another core's socket. A request
  that reaches a core which does not own its key is therefore relayed over
  a connection to the owner, as to another node; there is no hand-off of a
  connection.
- **The in-tree HTTP server is a test double.** It stores objects in
  memory and can be scripted to misbehave. The cache's serving is new code
  over the same head parser; the test server stays what it is, and becomes
  the simulated origin.
- **Checksums cover whole objects.** S3 returns an object's CRC-64/NVME
  only for the whole object or a whole part, not for a range. A block of a
  larger object cannot be checked against it.

## Goals / Non-Goals
- Target: analytical workloads that read far more than they write. Reads
  are served from the cache; writes (an upsert, a load) go through it and
  fill it, as misses do. `immutable` and `through` are the modes the
  documentation leads with.
- Goals: a hit served in the time of one round trip on the fabric plus a
  lookup, with no copy, no allocation and no lock; a miss that costs S3's
  time plus one hop and is fetched once; never a wrong byte; never less
  available than the origin; the whole of it running in the simulator.
- Non-Goals: faster writes (a write is durable when the origin says so);
  a cache that is correct for buckets rewritten behind it without a stated
  mode; a file system; a general HTTP proxy; HTTP/2; durability of anything
  the cache holds.

## Decisions

### Shape
- **A library and a program.** `longshore_s3_cache::Cache` is a set like `Net`
  and `Files`: `CacheConfig::plan(limits, sizes)` returns the `Limits` with
  its sockets, files, buffers, operations and tokens added;
  `Cache::new(config, &limits)` makes every table; `on_completion`, `poll`
  and `next_event` drive it. It borrows the `Io`, the `Extents` of the
  aligned class, the `Files` of the disk tier and the stores of its
  origins on each call. `longshore-cached` is the loop around it: one
  thread a core, pinned, each with its own backend. Alternative considered:
  the cache inside `longshore_s3::client`'s I/O threads. Refused: the
  client's threads serve callers through mailboxes, and a hop a request is
  what T4's shared mode measured as its whole cost (20 to 40 µs).
- **A shard is a core.** Each core's `Cache` owns its connections, its
  slice of memory, its region of every drive, its index and its stores.
  Nothing is shared, so nothing is locked (principle 1).

### Storage
- **Blocks and chunks of one size, 1 MiB unless configured** (T4 `doc/03`,
  decisions 1 and 2). A block is bytes `[k·B, (k+1)·B)` of an object
  version; a chunk is one buffer of the aligned class or one `B`-sized
  place in a cache file. Any free chunk holds any block: nothing fragments.
  `B` is fixed at build, a power of two from 64 KiB to 16 MiB. An object
  smaller than a block takes a whole chunk (Later: packing).
- **The memory tier is the aligned pool.** A hit is `Op::SendZc` from the
  chunk; a fill is the store's response landing in the chunk; a demotion is
  a direct write from the chunk. One buffer, three uses, no copy. Chunk
  lifetimes are `Extents`: a send, a write and a fill each hold the chunk,
  and its generation rises when the last lets go.
- **A version is an ETag at a path, and its number is never reused** (T4
  decision 5). The path table maps (origin, key) to version number, ETag,
  size and when it was last confirmed; the block table maps (version
  number, block number) to a memory chunk or a disk chunk. A block key is
  one `u64`: 40 bits of version, 24 of block. Both tables are of fixed
  capacity, open addressing, made at build: the block table has one entry a
  chunk at most, the path table a configured number, its keys in a fixed
  arena. A path that finds no room evicts the oldest path with no block in
  memory.
- **As built (tasks 1.2 to 1.4): the storage half is a set of its own,**
  `longshore_s3_cache::store::Store`, with a plan of its own, taking the
  caller's `Extents` on each call as `Files` does. It does no I/O, so its
  tests need no backend; the cache will hold one and drive it.
  - **Keys lie in the slots.** Each path slot has `key_max` bytes for its
    key (1,024 unless set; a request whose key is longer is answered
    400) and 96 for its
    ETag: no arena to fragment, and the cost, paths times `key_max`, is
    plain. A hash of the key in place of the key was refused: a collision
    would serve one object's bytes as another's.
  - **A changed or forgotten object's blocks go at once**, not when
    eviction finds them as in T4: the path's size bounds the probes, the
    chunks are free for the next fill, and every block in the tier is then
    of a path at its current version, which is what the check at rest
    checks.
  - **A hold says who is using a chunk.** The store holds each chunk that
    keeps a block; a fill and a read hold it too. Eviction takes the entry
    out and lets go of the store's hold, so a reader keeps its bytes and
    the chunk is free when the reader is done; a full tier whose victims
    are all being read gives a fill no chunk, and that block is served
    without being cached.
  - **The policy names victims and their fate** (dropped, or moved to disk
    once there is one) into a slice the store gives it, so it allocates
    nothing: up to eight, and a sixteenth of the tier at most.
  - **A probe ends whatever the table holds.** Both tables probe one pass
    at most, and a block number past the highest an object can have names
    nothing, where it would have named a block of the next version. The
    first mutation run of the store found both: the one as mutants that
    hung, the other as a mutant no test could tell from the code.
- **Tiers are exclusive** (T4 decision 8): a block is in memory or on disk,
  and the index names the one place.
- **Eviction at insertion, by a policy.** A fill or a promotion that finds
  its tier full first evicts a batch. `Placement` is a trait with T4's
  hooks (hit in memory, hit on disk: stay or promote, a fetched block:
  memory, disk or nowhere, victims of each tier); the default is CLOCK a
  tier, with a block written to disk only if it was hit since it was
  fetched, so that one scan does not wear the drives. S3-FIFO is to be
  measured against it before the default is called settled.
- **The disk tier is `Files`, direct, striped.** One cache file a drive a
  shard; chunk `c` is place `c / n` of file `c mod n`, so that a read of
  adjacent blocks reads every drive at once. Demotions are written off
  the read path, a bounded number at once.
- **As built (task 1.5): the store owns its tier's files.** A store
  planned with a disk tier plans a `Files` set of its own (a file slot a
  drive, an operation for every read and write in flight, tokens from a
  base the program gives) and is driven like any set: `on_completion`,
  `poll`, `next_event`. Only those, `open_disk` and `read` do I/O; `take`,
  `insert`, `find`, `learn` and `forget` stay as they were.
  - **Single writes, not sequences.** A sequence runs its writes one
    after another on whatever drives they fall, and a write that fails
    cancels those behind it. A demotion is one write, at most
    `disk_writes` (8) in flight: the drives work side by side, and one
    block's failure is its own.
  - **A victim never makes a fill wait for a drive.** A victim sent to
    disk is marked and written at the next `poll`; its chunk is free when
    its write has ended. Past the bound a victim is dropped instead. And
    with a disk tier the store evicts a batch ahead: whenever its free
    chunks and the victims on their way are fewer than a batch, so that
    the fill that comes next finds a chunk free.
  - **Every block on disk has a CRC-32C** (`longshore_crc`), taken from
    the chunk when the write starts, kept in the chunk table (and, from
    task 1.6, in the log record), checked when the block is read. The
    simulated drive tears, loses and misdirects writes without saying so
    and flips bits on reads; without a check each of those is another
    object's bytes or garbage served as a hit. With it they all end as a
    failed read does: the entry removed, the block fetched again. First
    principle 4 rules out cryptographic hashes of bodies, not this; the
    cost is one pass of `longshore_crc`'s kernel over a block at each end
    (its rates are in `bench/results/m24-crc-kernels.md`), on a path that
    does a disk I/O anyway. To be measured with the tier's benchmark.
  - **Only the block's sectors are written.** A last block shorter than
    a chunk is written and read up to a whole sector, not a whole chunk:
    an object of 1 KiB costs a 4 KiB write.
  - **A disk chunk is free, being written, kept, or doomed.** Doomed:
    its block was dropped while a read of it was in flight; it takes no
    other block until that read has ended, so the read cannot return
    another block's bytes under the old name.
  - **A read fills a memory chunk, and promotion keeps it.** `read`
    takes a chunk, reads the block into it, and the reader holds it. If
    the policy promotes, that chunk becomes the block's and the disk
    chunk is free: no copy, and the tiers stay exclusive. A second
    request for a block being read gets the same chunk. The default
    promotes at the second read on disk.
  - **A chunk the files are using takes no block.** `insert` refuses a
    chunk a read is filling or a write is still reading, whoever holds
    it: the read would write over the new block, and the write, ending
    later, would be taken for the new block's and leave the old one's
    bytes on disk under its name.
  - **Files that cannot be had turn the tier off**, not the cache: an
    open or a reserve that fails closes what was opened and reports why.
    The whole size is reserved at the open, so that a drive too small
    says so at the start and not as writes that fail one by one.
  - Still open: where a fetched block goes (memory, disk or nowhere) is
    the policy's to say and is asked with the fills (group 2). A drive
    that fails every write costs a write for each victim and loses no
    data; the store counts those (task 1.7) and does not yet give such a
    drive up on its own.
- **A log keeps the disk tier across a restart of the process, not across
  a reboot** (T4 `doc/13`). Records of blocks added and chunks freed, each
  with a CRC-32C, appended with no sync; an add is appended only after its
  block's write completed, a freed chunk is not reused until its record is
  appended. Replay checks every field and stops at the first record that
  does not check. A boot identifier in the header makes a log from before
  a reboot start the tier cold. The object store holds the truth: the tier
  promises warmth, never durability.
- **As built (task 1.6): the log.** A store planned `with_log` appends to
  a file of its own, buffered and never synced, through the tier's set of
  files.
  - **The chunk table keeps the order.** A chunk whose write ended well
    owes the log an add; a chunk the log names whose block is dropped
    owes it a free, and is free itself only when the write that carries
    that entry has ended. A block dropped before the log heard of it owes
    nothing and frees its chunk at once. What is owed waits in one queue
    through the table, first in first out, so the log reads in the order
    things happened.
  - **One write in flight, a record a write.** Entries are written into
    one of two chunks of the memory tier's class, the store's own, while
    the other is appended; a record is the entries of one write behind
    their length and CRC-32C. A kill loses whole records from the end,
    never half of one that counts.
  - **A log names no version.** A version is a number a store gives while
    it runs. Entries tie a block to its object by the slot of the path
    table the object was in; the store that takes the log back gives the
    object that slot again and a version of its own. So no two paths can
    come back at one version, whatever a log says, and nothing has to be
    carried over but the tables' contents.
  - **Each cache file starts with whose it is.** A sector before the
    first chunk holds the name of the start that claimed the file, its
    place among the tier's files and the tier's shape. A log is taken
    back only if it is of this boot, of this shape, and names the start
    every file names. A start that takes no log back writes its own name
    into every file before it writes a chunk: found in T4 as decision 13,
    a log beside files another cache has since written.
  - **A new log each start, renamed into place.** Whether the old log
    was taken back or not, the start writes a new one under a temporary
    name, holding exactly what the tier keeps, and renames it over the
    old. This is the log's only compaction. Killed at any point of it,
    the next start finds the old log or the new, both true.
  - **Replay believes nothing it can check.** A slot that is used and
    still has blocks, a chunk that is not free, a block the object does
    not have, a length that is not what such a block is written with, a
    free of a chunk that keeps nothing: each starts the tier cold, as a
    record that does not check does. Only a record cut by the log's end
    ends replay with what came before it.
  - **A store that keeps a log learns nothing until it has taken it
    back**, or given the tier up: the path slots are the log's to fill
    first.
  - **A log that fails.** While the store runs, the tier goes read-only:
    it gives back what it keeps and takes no more, so the log, which may
    end in half a record, names no chunk that is written again. While
    the new log is still being written at a start, the tier is off and
    the old log stays the true one.
  - **The simulator can end a process.** `SimIo::process_exit` drops
    what was in flight and closes every file, and keeps all that was
    written; `power_loss` loses what was not synced, which here is
    everything, and a reboot starts the tier cold by the boot's name.
  - Still open: the log grows while the store runs (26 bytes for a
    block that goes to disk and is later freed, and 18 bytes, an ETag
    and a key for each object first named there, behind 8 bytes a
    record) and is short again only at the next start. `Store::log_bytes`
    says how long it is. Rewriting it while the store runs is task 1.13
    (the user, 2026-11-30): the new log is written under the temporary
    name from a cursor over the chunk table, a bounded amount a poll;
    meanwhile every entry goes to the old log, and to the new one too if
    its chunk is behind the cursor, so that the new log is whole the
    moment the cursor reaches the end and is renamed over the old. A
    kill before the rename leaves the old log, which missed nothing.
- **As built (task 1.7): the store's counts.** `Store::counts` gives
  what the store counted since it was built, as `Cache::counts` does:
  hits in memory; blocks kept; times no chunk was to be had; victims by
  what became of them (dropped, written to disk, write failed); reads of
  the disk tier started and by how each ended (the block's bytes, failed,
  not the bytes written, the block dropped meanwhile); promotions; blocks
  dropped from a full disk tier; blocks that went with their object;
  versions named; paths given up; blocks taken back from a log; appends
  to it. Plain numbers the shard's own thread reads; how another thread
  reads them is task 1.8's, with its loom model. Misses, fills, relays,
  refusals and bytes served are the cache's to count, with the code that
  does them (groups 2 and 3).
- **As built (task 1.8): the store explored, and counts for another
  thread.**
  - **The exploration.** A store of two chunks in memory and two on a
    drive, with a log, and a driver that plays the cache: it learns,
    fetches, asks again, changes and forgets two objects. At every step
    the chooser says whether the driver does its next act or the backend
    completes what is in flight, so every way the acts fall between the
    completions is tried; and the process may be killed at any step and
    started again on the same files. After every start, and at the end,
    the driver asks for every block the store names, with nothing else
    in flight: each must be there.
  - **A tick completes all that is in flight.** A kill between ticks
    therefore never separates two operations started together, and the
    first run of the second deliberate bug was not found. The backend
    holding an operation back for a tick is a fault the simulator has;
    with it among the faults placed, a block's write is still in flight
    when its append has ended and the process dies.
  - **The two deliberate bugs.** A write to disk that ends is believed
    whatever became of its block meanwhile (found as books that disagree,
    when an object changes while its block is written); and the log is
    owed a block's place when its write starts (found as a block named
    that is not there, after a kill between the append and the write).
  - **What the digest leaves out** (the author of stateright, by way of
    the user: remove state that is not relevant to the properties).
    Counts are compiled out of an explored build. The store's digest
    takes what a table holds and not where in the table it lies, which
    depends on the order things came and went; of a slot's room for a
    key and an ETag, the key and the ETag; of a chunk, its block if it
    holds one. Bounds: two objects, two chunks a tier, twelve acts.
  - **Counts for another thread: a board.** `board::<N>()` gives the
    end that posts, one, and ends that read. A post writes a turn number
    that says one is in progress, the numbers, and the turn again; a
    read takes the numbers between two looks at the turn and reads again
    if it moved or a post was in progress. No lock, and the poster never
    waits. Acquire and release orderings suffice, so the loom model
    checks it as it runs: a reader that saw any number of a post finds
    the turn moved. What is promised is what the model checks: a read is
    of one post, a reader never goes back, and a reader ordered after a
    post sees it; a reader that nothing orders after a post may still be
    given the one before.
- **As built (task 1.9): the reserve.** A store planned `with_save`
  caches, in both tiers together, no more blocks than its disk tier has
  chunks. That is the whole rule, and it is kept at the one place a block
  is added: a fetched block that would be one too many first costs a
  batch of the policy's victims on disk, and is not cached if the policy
  gives none up. A block that moves between the tiers changes nothing.
  Counted in blocks and not in free chunks, the rule does not waver with
  what is in flight: a chunk being written, or waiting for the log to
  free it, is room that is on its way, and a stop waits for it. The plan
  refuses the setting without a log, and with a disk tier smaller than
  the memory tier. The check at rest has the rule.
- **As built (task 1.10): the save at a planned stop.** `Store::save`
  begins it, for a store that kept room; `StoreEvent::Saved` ends it.
  - **The policy gives the order, a block at a time.** `Placement` has
    one hook more, `memory_to_save`: the next chunks to write, the most
    worth having back first, each named once, none when there is no
    more. CLOCK has no order of last use, only its marks, so the default
    goes three rounds over the chunks: read since the hand last passed,
    read at all, the rest. A block that comes into a chunk behind a
    round's place is saved in the next round, and after the last not at
    all: "saved if its fetch ends before the save reaches it".
  - **The tier's own writes, and no victim on disk.** A block the stop
    names goes the way a memory victim goes, as many at once as the tier
    writes, each with its place in the order; the log's entry for it is
    a `Saved` entry that carries that place, which the restore reads.
    A stop starts a write only when a chunk is free for it, and the
    reserve says one will be: it never gives up a block on disk.
  - **The caller owns the clock.** The store has no timer. When the
    time a stop was given has passed, the cache says `end_save`: no more
    writes are started, and the stop goes on with what it has.
  - **Then the syncs, and the mark.** Each cache file, the log, and the
    directory each of them lies in, one after another; then a record
    that holds only a mark, and the log synced once more. The
    directories are there because a name that was never synced is gone
    after a power loss. The simulator loses exactly that: across a
    power loss with no stop before it the test finds no file, and after
    a stop every block. A sync or the mark that fails ends the stop with
    no mark and the tier read-only.
  - **A stopped tier writes nothing.** It still gives back what it
    keeps; a victim named for disk is dropped, and what is dropped is
    not said to the log, which ends in its mark.
- **As built (task 1.11): the restore.**
  - **A marked log is taken back in any boot.** A log of another boot
    must end in its mark with nothing behind it; a log of this boot is
    taken back as before, mark or no mark.
  - **The mark is written over where it lies.** A stop writes its mark
    as a record of its own, the last of its log, so the start that
    takes it back writes a `Retracted` record over it and syncs the old
    log, before it closes that log, starts its own or writes a chunk.
    Power lost before that sync leaves the mark, or half a record that
    is none, and chunks nobody has touched; after it, no mark, and the
    start after a reboot is cold. The test loses power after each tick
    of such a start and finds all four blocks or none.
  - **A cold start syncs its claim.** Until here a claim was written and
    not synced, which was enough while no log outlasted a boot. A marked
    log does. A start that cannot read it starts cold and writes chunks;
    power is lost; the new log's name is gone, and the stop's log is
    there again, whole and marked. So a start that takes no log back
    syncs its name into each cache file before it writes a chunk, and
    the marked log names files that are another start's.
  - **A start that fails wrote no chunk.** The tier is off, and the
    start after it finds the stop whole or starts cold; each operation
    of the start is failed in turn. That test found a store that never
    came to rest: `at_rest` waited for what an off tier still owed a log
    it will never write.
  - **The store brings the blocks back itself.** Replay keeps, for a
    store that kept room for a save, the disk chunk of each place in the
    stop's order. Once the tier is ready a poll starts reads of the
    store's own, in that order, while fewer than half the reads the tier
    makes at once are in flight, and while more chunks are free than a
    fill's batch. Such a read raises no event. A request for a block
    being read joins the read and gets its event; a request's own read
    of a saved block moves it to memory whatever the policy says of a
    disk hit. `reloaded` counts the blocks the store's own reads
    brought back.
  - **A kill loses what was back.** The blocks in memory go with the
    process, as at any kill; the tiers are exclusive, and their disk
    chunks were freed. The ones not yet brought back keep their place:
    the new log says it of them, and the next start goes on.
  - **A stop that begins ends the order of the one before.** A block an
    earlier stop saved, which no start brought back because the memory
    tier keeps a batch free, would otherwise be brought back by every
    later start as if it had been in memory. `save` clears the places
    and the log is told with a `Saving` entry before any block the stop
    saves; replay clears them there.
  - **A store that keeps no room for a save** takes saved blocks as
    blocks on disk.
  - **Formats.** The header's format number is the test: one this build
    does not write is not read, and the tier starts cold. An entry of a
    kind the format has not makes its record one that does not check.
  - Confirming a restored block's path under a mode that asks is task
    4.2: the store has no modes, and a path taken back is one not yet
    confirmed.
- **As built (task 1.12): stops and starts simulated and explored.**
  - **Three kinds of test.** Sweeps (`tests/store/points.rs`, beside
    those of `saving` and `marked`): power lost, the process killed, an
    operation failed, at each point in turn of a stop and of the start
    after it, across a reboot and within one boot. A campaign
    (`cycles.rs`): twelve lives a seed on the same drives, each a
    workload ended one of six ways and followed by a start that is cut
    short one time in four, on drives that work and on drives with every
    fault at a rate. An exploration (`tests/explore/stops.rs`): a run
    that fills memory, stops, starts again in the same boot or the next
    and writes the stop's chunks again, with the process ended anywhere
    and, at a power loss, all, none or a part of each unsynced write
    kept.
  - **What a start names is there.** The exploration's check counts: a
    block the store named when it came to be ready and then found amiss
    and dropped on its own is as much missing as one a request found
    amiss. Without that the deliberate bug hid behind the CRC: the
    store's own read of a saved block caught the wrong bytes first.
  - **The deliberate bug**, `cache_mark_not_retracted`: the mark left
    to stand. Found as a start in the next boot that names a block
    whose chunk was written again.
  - **What they found.** A stop with nothing in memory and no chunk
    free on disk never ended: it waited for a chunk before it asked
    whether there was a block. A log that named an object, freed its
    blocks, and named it again in another slot of the path table was
    refused whole, so a store whose objects came and went started
    cold. A tier that went off while it wrote its new log went on to
    rename that log, unfinished, over the old one, and came back
    "ready" with no file to append to. And the loss below.
  - **Killed between the retraction and the new log.** After a reboot,
    a start that had written over the mark and was killed before its
    own log was in place left a log of another boot with no mark: the
    next start was cold, though no chunk had been touched. The record
    written over the mark now names the boot it is written in. A start
    in that boot that finds the log still in place takes it back: the
    start that wrote the record never came to be ready, or its own log
    would be there instead. A start in a later boot does not: the
    name may have gone back to this log after chunks were written.
  - The explorations' driver is one stage both scenarios stand on
    (`tests/explore/stage.rs`).
- **As built (task 1.13): the log rewritten while the store runs.**
  - **The old log stays the true one until the rename.** It hears
    everything, as before, and a chunk it named is written again only
    when it has been told. Nothing of the tier waits for the new log.
  - **The new log, in three stretches.** *Its base:* a cursor goes over
    the chunk table and says of each chunk the old log names what it
    keeps, of as many chunks a poll as the plan gives (`with_log_scan`,
    256 unset); a chunk it has nothing to say of is passed as it is
    met, so that a rewrite always has an operation in flight until its
    base is written, and never waits for somebody else's; what the old log is told meanwhile
    of a chunk the cursor has passed, the new one is told too. Both go
    into a chunk of the new log's own, used as two halves so that one
    is filled while the other is appended. *Level:* a chunk the old log
    named when the cursor passed, whose block was gone already, is one
    the new log never named; such chunks are counted, and when the old
    log has been told of the last that it is free, the two logs say the
    same of every chunk. *Both:* from there every record is written to
    both files, the same bytes from the same buffer, and is appended,
    and its chunks freed, when both writes have ended. So the new log
    too names no chunk that is written again, and when what it had in
    its own chunk is appended it is renamed over the old.
  - **Why both at the end.** A base and its changes never meet under
    load: there is always one more change. Writing every record to both
    makes the two logs equal for good, and the moment of the rename
    stops mattering: killed before it or after it, the log in place is
    whole and true. The cost is one more write a record for the few
    records of that stretch.
  - **While the rename is in flight nobody knows which log is in
    place.** A write to either that fails then is held, no chunk freed,
    until the rename has ended: a failure on the log that turns out not
    to be in place is nothing, and one on the log that is in place is
    the log failing, as ever.
  - **A path is named in a log by number.** Each log has a number, and
    a path carries the number of the last log that named it. The log in
    use has named a path whose number is its own or a later one, since
    a new log says nothing the one in use has not said; the new log has
    named the paths that carry its own. No table is cleared when a
    rewrite begins or ends.
  - **Given up.** The new file is closed, and the rewrite is over when
    that close has ended: the files report it after everything that was
    in flight on the file, so nothing of a rewrite that was given up is
    taken for the next one's.
  - **When.** Past the bound the plan gives (`with_log_most`, sixteen
    blocks unset, never for 0); after a rewrite, when the new log has
    grown to twice its length and past the bound, so that a log whose
    base alone is longer than the bound is not rewritten for ever. A
    rewrite that fails is given up, counted, and tried again when the
    log has grown by a quarter of the bound.
  - **A planned stop** that begins meanwhile writes its blocks, and
    syncs and marks when the rewrite has ended.
  - **What it costs the plan:** a third chunk of the memory tier's
    class, two more operations (an append to each log and the rename
    at once), no file: the old log and the new were already two.
  - **Tests.** A store that rewrites its log does the same work, tick
    for tick, as one that never does; a kill at every tick of a
    rewrite; every operation of a rewrite under load failed in turn, in
    runs of three shapes, which reaches each way a write can fail
    around the rename; a stop begun at every tick; the campaign of
    lives with a log so short that it is rewritten well over a hundred
    times; the
    allocation guard; and an exploration with the log rewritten
    whenever it has doubled and a kill anywhere (44,853 states).
  - **What the mutation run of the group showed** (1,801 mutants, 100
    surviving and 26 hung). The digest the explorations merge states by
    had no test of its own, since the explorations do not run under
    it: now each part is pinned, and the bytes a log will read again
    are named to the byte. A rewrite's base had never taken more than
    one poll in any test, so nothing told a chunk the cursor had passed
    from one it had not: the bound a poll is a setting, and every
    rewrite test runs with a chunk a poll too. That showed a rewrite
    that could sit with nothing in flight, waiting for somebody else's
    poll; a chunk it has nothing to say of is now passed as it is met.
    Loops that a wrong policy or a wrong number could make endless are
    bounded: what a stop asks its policy for, what a start looks at to
    bring back, the entries of one fill of the log, a run of the block
    table. A stop is checked not to sync while a block is on its way
    (the check at rest), and one write of a new log's own is in flight
    at a time. The count of operations in flight on a new file is gone:
    a rewrite given up is over when its file's close has ended. And the
    tests no longer hang where the store would: a deck gives a store
    twenty thousand ticks, a read of a board five seconds.
  - **No deliberate bug of its own.** The one tried, a chunk freed that
    the new log is not told of, is not reached by the exploration's
    run, and the others either fail safe (the next start refuses the
    log and starts cold) or need two operations held back and a kill.
    The sweeps reach that path; the group's mutation run will say what
    they do not check.
- **A planned stop saves the memory tier, when set to** (the user,
  2026-11-30: a rolling update should not cost a node its warmth). The
  saved blocks go to the disk tier, by the disk tier's own means: its
  batches, its striping, its log. No second file, no second format, no
  third place a block can be. What makes that possible is a reserve: with
  the setting on, the disk tier keeps free as many chunks as the memory
  tier holds blocks (blocks in memory plus blocks on disk never exceed the
  disk tier's chunks), so a stop demotes everything and evicts nothing.
  The cost is said plainly: the disk tier holds that much less cold data,
  a disk tier at least as large as the memory tier is required, and a
  fill may drop a disk victim earlier than it would have.
  - **Order and bound.** The policy gives the order, most recently hit
    first by default, so that a save cut off by its bound, or by a kill,
    keeps the best part. The bound is the cache's own; an orchestrator's
    grace period has to exceed it (64 GiB over four drives at 3 GB/s each
    is about 6 s, over one about 22 s).
  - **Restore without waiting.** After the restart the saved blocks are
    disk blocks like any other: hits from the first request, one direct
    read each. Their log records say they came from memory and in what
    order; they are promoted when hit, and by a background pass in that
    order, below every request, until memory holds them again and the
    reserve is free again. A cache therefore serves as soon as its log is
    replayed, and is as fast as before within the seconds the drives need.
  - **Across a reboot too.** A planned stop can afford what a running
    cache cannot: it ends with one sync of the cache files and the log and
    a synced mark. A log that ends in the mark is taken back after a
    reboot, which a node's own upgrade causes. The start that follows
    retracts the mark with a sync before any chunk is written again;
    otherwise a crash after that start would leave a durable log naming
    chunks that have since been given other blocks. Two syncs, one at
    each end of a run, none while it serves.
  - **Formats are versioned.** A newer program takes back a log it reads
    and starts cold on one it does not.
  - **Nothing here weakens a mode.** A restored block is a block kept from
    an earlier run: under `through` and `ttl` its path is confirmed before
    its first hit; under `immutable` it is served.
- **Huge pages for the pool** where the system gives them, touched at
  build (T4 `doc/05`: 17 million first-touch faults cost most of its fill
  rate). This is the backend's allocation of the pool, asked for through
  `Limits`, and its absence changes nothing but speed.

### Filling
- **A claim a block.** The first request that needs a block the cache does
  not hold claims it, takes a memory chunk and starts one GET; later
  requests for it wait on the claim. Claims are a fixed table. As each key
  has one owning shard, this is fetch-once for the whole cluster with no
  protocol between nodes.
- **As built (task 2.1): claims.** `longshore_s3_cache::fill::Claims`, a
  table of its own that does no I/O, as the store's index does none.
  - **Every request waits, the first one too.** `claim` tells the first
    request for a block to fetch and the later ones to wait, and each is
    one of those that wait for the claim. `end` says how the fetch
    ended; `next_answer` hands out the answers, one a request, claims in
    the order they ended and of each claim the requests in the order
    they came. So the request that fetched is answered like the rest,
    and the code that serves has one path for both.
  - **Ending takes the same time whoever waits.** A claim that ended
    goes to the end of a list of the ended with its waiters as they are;
    its key leaves the table at once, so the next request for the block
    fetches anew, and its place is free when its last answer is taken.
  - **A request is a number its caller chooses**, and a place it is
    given: with the place it leaves, in no time that depends on how
    many wait. A claim and a place carry a generation, so that one kept
    past its end names nothing.
  - **Why a fetch gave no block** is one of three for now: the status
    the origin answered, an answer that was not the block, no answer.
    Task 2.2 says which is which.
  - Checked by its own audit after every call of its tests, against a
    model in a property test, and under the allocation guard. Its
    digest comes with the exploration of fills (task 2.5).
- **Every fill names the version.** `S3::get` with `Expect::with_etag`: a
  412 means the object changed, so the path is forgotten, every block of
  the old version becomes unreachable (its number is never issued again),
  and the request starts over with a HEAD.
- **What is checked before a block is entered:** the status, that the
  `Content-Range` is the range asked, that the length is the block's, and
  the store's CRC-64/NVME where the answer covers the whole object. A
  fetch that is short, refused or mismatched enters nothing, and its
  waiters are answered with the origin's error.
- **As built (task 2.2): fills.** `longshore_s3_cache::fill::Fills`, the
  fetches in flight: a table of fixed size beside the claims, driven like
  the origin's store. `want` and `sight` take what a fetch works on (the
  backend, the cache's store and its holds, the origin's store) as one
  `Parts`; `on_done` is handed each operation of the origin's store that
  ended and says whether it was a fetch; `next_answer` hands out the
  claims' answers. A fetch keeps its place, its chunk and its path's key
  until the origin's store says how it ended: nothing stops it sooner,
  so nothing else writes the chunk while it runs.
  - **The first sight of a path is a HEAD**, and the first draft's other
    form, the first block's GET without a precondition, is not built. A
    request for the last bytes of an object needs the size before it
    knows a block to ask for; an empty object answers a ranged GET with
    416; and a block that is the whole object would come without the
    checksum a GET of the whole object brings. A HEAD is right for all
    three, and costs one round trip the first time a path is met, not a
    block. Requests for one unknown path wait on one HEAD, as requests
    for a block wait on one GET: a sight is a claim with no key
    (`Claims::open`), found by its path among the fetches in flight and
    joined by its handle (`Claims::join`). Answered well, the store has
    learned the path and the request looks again.
  - **A block that is the whole object is asked for without a range**,
    so that the origin's CRC-64/NVME comes with it and the origin's
    store compares it; every other block is a range of exactly its
    bytes, which S3 returns no checksum for.
  - **The judge** (`fill/judge.rs`) reads what the answer says and what
    was asked, and no byte of the body. A block is the block when the
    status is 206 with the `Content-Range` asked (and the object's size,
    where the answer says one), or 200 for an object asked whole; the
    body and the `Content-Length` are the block's length; the checksum,
    where one was compared, matched; and no header was unreadable. A 200
    for a range, another range, a short body, another 2xx: nothing is
    entered.
  - **An answer about another version is never the block.** The answer's
    ETag is compared with the one the fetch named, so an origin that does
    not heed `If-Match` is caught here: the precondition saves the
    transfer, the comparison is what the cache relies on. (The
    exploration's deliberate bug of task 2.5, a fill without `If-Match`,
    has to leave this comparison out as well to be a bug.)
  - **Forgetting is for the version the fetch named.** A 412, an answer
    of another ETag, or a 404 makes the cache forget the path only if it
    still knows it at the fetch's version; if it has learned another
    meanwhile, that stays. A block that came well for a version the path
    has left is entered under neither (`StoreError::Stale`).
  - **Why a fetch gave no block or no path** is one of five:
    `Origin(status)` as the origin said it, 404 among them; `Changed`;
    `Body`, a success that was not what was asked; `Transport`, no
    answer; `Unkept`, an answer the store did not keep (it is stopping,
    has no room, or cannot name the object: no ETag it can hold, too
    many blocks). A block that was entered from elsewhere while its
    fetch ran is there: `Filled`.
  - **Refusals before anything is sent** are typed (`FillError`): a key
    the origin's store cannot send, a version the path is not at, a
    block the version has not, no room for a fetch or for a waiter, no
    chunk free, the origin's store busy. Room for fetches is the table;
    a fetch that ended keeps its claim until its answers are taken, and
    there is room for as many of those again.
  - **A chunk is never written past.** `S3::get` is told the buffer and
    not its length: the bound is the store's buffer size
    (`S3::buffer_size`, added for this), and a body longer than that
    ends the fetch with no answer. `want` refuses a store whose buffer
    is larger than a block (`FillError::Buffer`), so the plan of a later
    group cannot get this wrong silently.
  - **Retries and time are the origin's store's**, within what the fills
    allow each fetch (`FillSizes::with_attempts`, `with_within_ns`): a
    503 or a broken connection is sent again there, and a deadline on
    the backend's clock gives a fetch up. The race of task 2.3 is beside
    this.
  - Checked by the judge's own tests on answers of every kind; by the
    fetches run against the in-tree origin on the simulator through the
    real S3 store (`tests/common/origin.rs`), with the books of fills
    and store checked after every call (`Fills::audit`); and under the
    allocation guard. The faulty origin, the trace hashes and the
    exploration are tasks 2.4 and 2.5.
- **A slow fetch is raced once** (T4 `doc/06`, decisions 8 and 10): when a
  GET runs past the p90 of the last 64 fill times, or 500 ms before 64 were
  seen, a second GET for the same block starts into a second chunk; the
  first to finish is entered, the other's chunk is released when its GET
  ends. Racing more than two measured no better.
- **Fills in flight are capped** by count, sized from the link's rate and
  an unloaded fill time (T4 decision 11); beyond it a claim waits its turn
  in order. A raced second GET goes beside the cap.
- **As built (task 2.3): the cap, its room, and the race.** A fetch is a
  place in the fills' table with up to two requests to its origin in
  flight, and is in one of three stages: it waits its turn; it is in
  flight and its requests wait; or its requests are answered and one of
  two requests to the origin still runs.
  - **The bound is on fetches whose requests wait.** `FillSizes::new`
    gives it; `with_room` a waiting room behind it; `with_races` the
    second requests there may be at once, beside it. Both are none
    unless asked for. The table has a place for each, so the origins'
    stores are asked for `fills + races` requests at once at most
    (`FillSizes::requests`), and as many chunks are held.
  - **A fetch that waits is a claim like any other.** It takes no chunk
    and sends nothing until its turn; requests for its block or path
    join it meanwhile. Turns are in the order of coming, and none
    overtakes: a fetch that comes while one waits waits behind it, even
    if one in flight has just ended. `Fills::poll`, once a turn of the
    caller's loop, starts what waits. One that cannot start when its
    turn comes is answered like a fetch that ran: `Changed` if the path
    has left its version, `Unkept` if the cache's store has no chunk,
    `Transport` if the origin's store takes no request. Past the room a
    request is refused (`FillError::Fills`), which serving answers with
    a 503 and a hint to come again.
  - **The delay is the p90 of the cache's latest 64 fetches of a block**,
    from the request to the block entered, and half a second until 64
    were measured (`RACE_SAMPLES`, `RACE_FIRST_NS`). Every request that
    brings its block is measured, the one that lost a race too, so that
    racing does not hide the slow ones from the measure. Nothing an
    origin says enters it.
  - **Stragglers are found without a search.** Blocks in flight that
    were asked for once are a list in the order they were sent; the
    first is the one due first, whatever the delay has become since.
    `poll` looks at the first only, and `Fills::race_due_ns` says when
    it is due, for a caller with nothing else to do to wake by.
  - **Tried once.** A block that is due is asked a second time, into a
    chunk taken then, or it is not raced at all: when the path has left
    its version, the cache's store has no chunk, or the origin's store
    takes no request. So no block is due at every poll. One that is due
    while as many second requests are in flight as may be stays due
    until one of them ends.
  - **Which request ends the fetch.** The first to end well; or the
    first to say that the object changed or is gone, which the other
    would say too. A request that fails otherwise while the other is in
    flight ends nothing: the other is the fetch now. With both failed,
    the requests are told the failure of the last.
  - **The one that lost is judged like any other**, with nobody waiting.
    It holds its chunk until the origin's store says it ended, since
    nothing can stop it sooner; a block it brings is there already, and
    a refusal it brings makes the cache forget the path as any refusal
    does. Until it ends it counts as a second request, so the bound on
    those is a bound on requests at the origin.
  - **Paths of several origins.** The fills are handed the stores of the
    origins as a slice (`Parts::new`), a path of origin `n` being
    fetched through `origins[n]`: what waits is started by `poll`
    through its own origin's store, whichever store's operation ended.
    One bound and one room serve them all, as one link does.
  - **The first sight of a path is not raced.** It has no body, and its
    time is not a fill's; it waits its turn and counts in the bound
    like a block.
  - Checked on the simulator against the in-tree origin, with requests
    that hang and requests that are merely slower than the fetches
    before them; the table's check (`Fills::audit`) knows the stages,
    the three lists and the bounds, and is shown each kind of broken
    books.
- **As built (task 2.4): the faulty origin.** The in-tree server is the
  origin of every test of the fills, on the same simulated backend as
  the cache's store and the S3 store that fetches from it
  (`tests/common/origin.rs`); what it holds was put there through that
  S3 store, so its ETags, ranges and checksums are its own.
  - **What it can be told to do with a request.** It already stalled,
    closed without an answer, answered with any status or with bytes
    given whole, and flipped a bit of a body. Three things a fill has to
    survive were missing for a fetch of a range, and were added to it
    (`longshore_http_client::server::Behavior`): `TruncateBody` now cuts
    the body of a range short as it did that of an object; `HalfRange`
    answers with a valid 206 of half the range asked; `IgnoreRange`
    answers a range with the whole object. Objects change and vanish by
    being stored anew and erased.
  - **A campaign by seed** (`tests/fill/campaign.rs`): requests for
    paths and blocks come in bursts, wait and leave, while the origin is
    told at random to misbehave and its objects are stored anew and
    erased underneath, on a quiet network and on one with resets, short
    sends, receives in parts and delays. Whatever happens, each request
    that stays is answered once and none that left; every block the
    store holds is compared with the bytes of the object its version's
    ETag names, out of every object the origin was ever given; the books
    of fills and store agree after every call; and at the end the fills
    are at rest with no chunk kept. The seeds are chosen so that every
    way a fetch ends is met, with the bound, the room and the race at
    work, and the test says so.
  - **A trace hash a path** (`tests/fill/paths.rs`): each path of a fill
    is a small run that replays to the same hash of every completion
    the backend delivered, the same time and the same answers, and no
    two paths are the same run, with one pair that must be: a whole
    object that comes damaged is, completion for completion, the run of
    one that comes whole, since the hash is of tokens, results and
    times and of no byte of a body; the answers tell them apart. The
    same paths replay on a network with faults, seed by seed; a
    campaign replays by its seed, and another seed is another run.
  - **What the network cannot be allowed to do here is flip bits.** A
    fetch of a range carries no checksum of its bytes: S3 gives one for
    whole objects only. On a plain connection a bit that TCP's own
    checksum missed would be cached; over TLS the record's tag catches
    it. The cache's promise for a block of a larger object therefore
    rests on the connection, and the faults of these runs are those a
    connection survives. A block that is the whole object is checked
    against the origin's CRC-64/NVME, and that is tested with a flipped
    bit.
- **As built (task 2.5): the exploration of fills.** `tests/explore/fills.rs`
  runs the cache's store, the S3 store and the in-tree origin on one
  backend whose every choice is the chooser's. Requests read both blocks
  of an object through fills that allow one fetch at a time, room for
  one more to wait and one second request; the origin stalls a request,
  and the object is stored anew underneath with other bytes of the same
  length (`Server::store_object`, added for this: an object changed by
  someone else at once, so that the change is one step the explorer can
  put between any two completions). A request that learned the path, or
  found the object changed, starts over, as serving will make it.
  - **What must hold:** a block the fills enter is the bytes of the
    version it is entered under, compared with every object the origin
    was ever given; each request that stays is answered exactly once and
    none that left; the books of fills and store agree after every step;
    every completion and every ended operation is someone's; and at the
    end nothing waits and no chunk is held but by a block. The cases it
    must reach: a request waiting on another's fetch, a fetch waiting its
    turn, a slow fetch raced, a fetch answered while its other request
    runs on, an object found changed, a request that started over and got
    its block of the new version, a request that left.
  - **The deliberate bug** (`cache_fill_without_if_match`) sends no
    precondition and, as the note of task 2.2 said it must, no longer
    compares the answer's ETag either: then a block of the new version
    is entered under the old, and the exploration finds it.
  - **Digests.** `Fills` and `Claims` digest what can change what they do
    next (`fill/digest.rs`): a free slot by its link alone, a free waiter
    by its link and generation (the request it last held is history),
    the bytes of a chunk while a request lands in it. The simulator's own
    choices on zero-copy sends take their usual course here: every body
    is sent so, and each choice multiplied the runs without changing
    anything the fills see.
  - **Decided after a review of the fill code**, which found no defect
    that serves a wrong byte:
    - A 404 for a version the cache has left is no 404 to its requests:
      what the cache knows now may be there, and they start over
      (`Failed(Changed)`), as the spec says. Of the version it knows, a
      404 is the origin's answer and forgets the path.
    - A fetch's deadline (`with_within_ns`) is per request to the origin,
      from when it is sent: a fetch that waited is timed from its turn,
      and a second request from its own start.
    - A fetch that waits its turn is still sent when every request for
      it has left: the block is wanted, and cheap to keep.
    - An answer without an ETag is judged by the rest: the precondition
      is then what names the version. S3 always sends one. An origin
      whose GET and HEAD give the same object different ETags (a proxy
      that weakens them) caches nothing, and serves no wrong byte.
- **A block's bytes are never hashed by the cache** (principle 4).

### Serving
- **Plain HTTP/1.1 from the ring.** One request at a time a connection,
  pipelined requests answered in order, the head parsed in place. As
  built in group 0, and changed from the first draft of this document on
  two points that the code decided:
  - **One accept in flight, into a slot of the cache's own**, not an armed
    accept: a backend has one range of slots for armed accepts, and a
    `longshore_tcp` set on the same backend may hold it
    (`ConfigError::AcceptRangeTaken`). An accept that fails is followed by
    a wait that doubles from 1 ms to 1 s, on the time `poll` is given.
  - **A plain receive into the connection's own buffer**, not an armed
    receive from the buffer ring. A head is then contiguous, so it is
    parsed where it lies; the next receive is submitted only when the
    cache is ready for the next request, which is the back pressure a
    pipelining client needs and a multishot receive cannot give without a
    cancel; and a body the cache keeps (a write through it) is received
    straight into the chunk it will live in, which a ring of buffers
    cannot do. The price is two small buffers a connection (a head in, an
    answer's head out), and it is small beside the tiers.
- **A cache that cannot serve answers 503 `SlowDown`**, in S3's XML form,
  with `Retry-After`, and keeps the connection; what cannot be read as a
  request is answered 400 and closed; a request with a body the cache
  will not read is answered and closed. Group 0 is exactly this and
  nothing more: a cache that holds nothing, so that the four checks have
  the frame of every later group to work on (connections, the request
  that ends exactly once, the stop, the books) before a tier exists.
- **A hit:** verify, look up the path, check the mode (below), look up the
  blocks, hold their chunks, send the head from a small buffer and each
  block's bytes with `Op::SendZc` at the offset and length the range needs;
  the hold on a chunk is released at that send's last completion. A block
  on disk is read with one direct read into a free memory chunk, which
  becomes its chunk if the policy promotes it and is released after the
  send if not.
- **The cache is its own trust domain.** SigV4 is an HMAC, so the cache
  can check only signatures made with secrets it holds. It has its own
  table of access keys, each with the origins and prefixes it may read and
  may write, loaded at build and reread on the cache's schedule. A request
  is verified by recomputing `sigv4::signature` over its head with the
  key's secret, in constant time, with the date within 15 minutes. The
  cache reaches the origin with its own credentials. Presigned URLs and
  `aws-chunked` bodies are refused in this change (501).
- **Writes go through, and what was stored is kept** (the user,
  2026-11-30: the cache is filled by writes, an upsert, as well as by
  misses). PUT, DELETE, copy and the multipart calls are relayed to the
  origin with the cache's credentials, and the client is answered what the
  origin answered. A body is received into a memory chunk and stored from
  it (the store sends one buffer a request), so a PUT is bounded by a
  block and larger objects go up as multipart. When the origin
  acknowledges with an ETag, that chunk is entered as the new version's
  block: the read after the write is a hit, and the body was never
  copied. A multipart upload is kept the same way when every part but the
  last is exactly one block, the parts held under the upload until its
  completion is acknowledged; S3's smallest part is 5 MiB, so this needs a
  block of 8 MiB or 16 MiB, which is what a cache filled by large uploads
  is built with. Any other write, a refusal aside, forgets the path, as
  does one whose outcome is unknown. Parts kept for uploads in progress
  are bounded and timed out by the cache.
- **Listing is relayed**, and each entry's ETag and size are kept in the
  path table (T4 decision 11), so a reader that lists a table first sends
  no HEAD.
- **Errors are S3's.** What the origin refused is passed on with its
  status and code; what the cache refuses uses S3's XML error shape.
- **TLS.** The serving side can speak TLS 1.3 through `longshore_stream`,
  at what it costs: a sealed record is a copy and about 130 ms of CPU a GB
  against 29 in the clear (milestone 33). The fast path is plain HTTP on a
  network that encrypts below it: IPsec packet offload on the card
  (39 ms a GB, zero-copy kept, `docs/DGX-Spark-IPSEC-OFFLOAD.md`) or the
  cloud's own (AWS Nitro between supported instances).

- **As built (tasks 3.1–3.3): reads served.** A `Cache` now owns its store,
  its fills and its origins' S3 stores (`Cache::new(config, &limits,
  origins)`, each origin a bucket name and an `S3` the program built from
  `CacheConfig::origin_client` and started), and drives them all from its
  own `on_completion` and `poll`; the driving loop of `lib.rs` keeps its
  shape. `CacheConfig::plan` adds the store's chunks, each origin client's
  sockets, head buffers and tokens, and the fills' tokens to `Limits`.
  - **A read's life.** The head is parsed in place and the request read
    (`request.rs`: path-style and virtual-hosted buckets, the key decoded
    into the connection's own room, the kind of call). It is authorized
    (`access.rs`) before anything of the object is looked up. A path not
    known waits on the fills' sight; with the object known the conditions
    are checked against the known ETag (412, 304) and the range resolved
    (416). The body's pieces take places in a window of four per
    connection (at most sixteen): each is found in memory and held, read
    from disk into a chunk, or fetched. The head goes out when the first
    piece is in hand and the version is still current (else the request
    starts over, at most four times), then the pieces strictly in order,
    each by `Op::SendZc` from its chunk, its hold released at the send's
    last completion. A fill that fails before the head went out is
    answered in S3's form (404 `NoSuchKey`, 503 `ServiceUnavailable` or
    `SlowDown`, 500); after it, the connection is closed.
  - **Bounds.** A head must come within 20 s of when the cache began to
    read it (which also closes idle kept-alive connections), and an answer
    must make progress within 20 s; past either the connection is closed
    and all it holds released. A request waiting on the origin or a drive
    is under the fills' and the store's own bounds, not a client's.
  - **Verification** (`keys.rs`, `longshore_s3::sigv4::verify`). The cache's
    own key table, read from a file of `ID SECRET ORIGIN:RIGHTS:PREFIX...`
    lines and reread on its schedule (a reread that fails or does not
    parse keeps the table; a key removed is refused from the next reread
    on). A request's SigV4 signature is recomputed over its head and
    compared in constant time, the date within 15 minutes; an unknown key
    is verified against a decoy secret, so it takes as long. The grant of
    the longest prefix decides. Presigned queries, `aws-chunked` bodies,
    SigV2 and SigV4a are answered 501; any other failure 403, with nothing
    revealed. A cache built with no key table refuses every request, or
    trusts every one when told to (`Cache::trusting`, for tests and for a
    network that is the trust boundary).
  - **Choices where S3 is unsure or silent:** a range of the whole object
    (`bytes=0-`) is a 206; a 304 carries no `Content-Length`; a bucket the
    cache does not serve is a 403, so that nothing about buckets leaks;
    `If-Match` is compared strongly and a weak ETag never matches it.
  - **Left open:** a client that closes while its request waits on a fetch
    is noticed at the next send to it, a bound or a stop, since no receive
    is in flight during an answer; the next pipelined request waits for the
    last completions of the previous body; `Last-Modified` and
    `Content-Type` are not sent (the store keeps neither); the defaults
    (fills 8, room 8, races 2, window 4, bounds 20 s) are to be measured.

- **As built (tasks 3.4, 3.7): writes relayed, bodies kept.**
  - **PUT.** Verified with a write grant; a `Content-Length` over one block
    is answered 400 `EntityTooLarge`, a chunked or unstated length 411,
    conditions but `If-None-Match: *` 501, all before the body is read. The
    body is received into a chunk taken from the store (what came with the
    head is moved into it, at most one head buffer: the one copy) and
    stored from that chunk; acknowledged with an ETag, the same chunk is
    entered as block 0 of the new version, so the read after the write is
    a hit from the buffer the body arrived in. A refusal (4xx) is passed on
    with the origin's own code, now given by the S3 store
    (`S3::said()`); a 5xx or no answer forgets the path, the latter
    answered 503 with `Retry-After`, all before the answer goes out.
    DELETE and copy forget the path (a copy, its destination's) on success.
  - **Multipart.** An upload begun through the cache takes a place in a
    fixed table (4 uploads of 16 parts by default, `with_uploads`); each
    part's body is received into a chunk, stored from it, and kept under
    its number; a completion whose manifest names exactly the kept parts
    in order, each but the last a whole block, enters them as the new
    version's blocks. Anything else, an abort, or no part and no end
    within 60 s (`with_upload_ns`) releases the parts and forgets the
    path; a refused completion keeps the upload for the client's retry.
  - **Listing.** Relayed page by page (`max-keys` at most what fits a
    block), the origin's document sent back byte for byte from the chunk
    it landed in, and each listed object's ETag and size learned, only for
    paths the store knows or has a free slot for, so a long listing never
    pushes out what is cached. The first read of a listed object is then
    the GET of a block, with no HEAD.
  - **Not relayed:** a PUT's `Content-Type`, metadata and the client's own
    checksums (the cache sends its own CRC-64/NVME); the in-tree origin's
    listing gained ETags, and its completion the assembled object's tag,
    as S3's have. Writes and the reads of their key do not yet meet in one
    place against a fill in flight (a HEAD sent before a write lands can
    relearn the old ETag): that race is group 4's.

- **As built (task 3.5): TLS.** A cache planned `with_tls()` and given a
  certificate (`Cache::with_tls(ServerSetup)`) serves every connection
  over TLS 1.3 through `longshore_stream`; the connection's states, bounds
  and books are the ones it has in the clear, and only the point where an
  operation is submitted changes (`Cache::put`): a receive becomes the
  stream's (the first runs the handshake, under the head bound), a send
  the stream's, a close resets it first. A head or a body is sealed from
  its answer buffer or chunk into the connection's TLS send buffer and
  sent from there: the one copy on the serving path, documented where TLS
  is asked for. Bodies received (PUT, parts) are opened straight into
  their chunk. The plain path is untouched: `SendZc` from chunks, no new
  state, one check compiled out without `tls-core`. The plan adds two
  buffers a connection of at least a record's size; a cache planned for
  TLS that is given no certificate refuses to listen, so it never serves
  in the clear by mistake. Features as the other crates have them
  (`aws-lc` by default, `ring`, `rustls`, `tls-core`), forwarded by the
  facade; with `--no-default-features` no TLS is built and a TLS setting is
  refused at plan (`ConfigError::Tls`). Left open: no ALPN, and no
  exploration of TLS serving yet (its digest is in place).

- **As built (tasks 3.6, 3.8): serving explored and fuzzed.** Three
  explorations, each as small as its property needs, beside the one of
  group 0 (`tests/explore/serving_*.rs`): a block evicted while a
  zero-copy send of it is in flight (one memory chunk, two readers);
  a client hanging up anywhere in its answer, while another waits on the
  same fetch; and refusals (forged, outside the key's prefix, of a cached
  object and of one that is not there) answered byte for byte alike, with
  nothing asked of the origin and nothing learned. Because the simulator
  copies a send's bytes when it takes them, a wrapper keeps each zero-copy
  send's bytes from its submission and checks after every tick that no
  one wrote its buffer before the send's last completion. The deliberate
  bug `cache_hold_released_early` (a send's first completion taken for its
  last) is found by the eviction scenario. A fuzz target drives the whole
  cache with two clients whose bytes the fuzzer chooses
  (`fuzz/fuzz_targets/cache_client.rs`), its books checked after every
  call and every chunk free at the end. The exploration of group 0 with
  two faults now takes one departure from the first order, not two: with
  reads served for real it had grown to three million states.

- **As built (after group 4): headers and metadata kept whole, and
  settings.** The user, 2026-12-01: "You cannot drop any header or
  metadata whatsoever just because it's a cache." The rule since: a client
  pointed at the cache sees what it would see at the origin; what the
  cache cannot keep whole it relays uncached, and never trims.
  - **Reads.** Each path keeps its object's describing lines (every header
    of the origin's HEAD or GET but the transport and per-response ones and
    the ETag, kept apart) exactly as sent, in order, in a fixed room a path
    (`StoreSizes::with_headers_max`, 4 KiB by default, at most what an
    answer buffer holds). A read's head carries them as S3 would for that
    answer (all on 200 and HEAD, the checksums only when asked, none of
    them on 206; on 304 the ones S3 sends). A path whose lines are unknown
    (taken back from the log, a PUT's body kept, a completion, a listing)
    is confirmed with one HEAD before its first hit, in every mode; one
    whose lines do not fit, or came cut, is relayed uncached with all of
    them. The log is unchanged.
  - **Writes.** Every header of the client's request but the hop-by-hop
    and signing ones reaches the origin, signed (`longshore_s3`'s `Options`,
    64 headers in 8 KiB, on `put_with`, `copy_with`, the multipart calls);
    conditions are relayed, not refused; a client's checksum replaces the
    cache's. A header that cannot be carried is refused with 400 before
    anything is sent. The client is answered the origin's own lines and,
    for an error or a copy, its document byte for byte
    (`S3::said_head`).
  - **What the cache does not serve, the origin answers whole.** Every
    call the cache has no name for (a bucket's, an object's tags, ACL,
    retention, attributes, versions, a DeleteObjects, ListParts, ...),
    a copy, and a listing, is sent on as the client made it
    (`S3::forward`: its method, its query as written, every end-to-end
    header, `Range` and `x-amz-copy-source` included, its body) and
    answered with the origin's status, lines and document whole
    (`Reply::Origin`). The cache adds nothing to such an answer and takes
    nothing from it. What a call sent on whole may change is forgotten
    once it is answered, however it was answered: its key, or every
    `<Key>` of a DeleteObjects' body; the reads of its origin are relayed
    while a DeleteObjects is there. A listing still teaches each object's
    ETag and size, unless its keys are URL-encoded; one whose document is
    more than a block is not held, and is answered 503.
  - **Reads the cache does not serve from its tiers** are relayed whole:
    of a version, a part or with `response-*` overrides; with a customer's
    key (SSE-C), a payer (`x-amz-request-payer`) or an expected owner;
    and any read the origin refused to the cache's own fill or question,
    so that the client gets the origin's 404, 403, 400 and its document,
    never the cache's. A HEAD is sent on whole. A GET is first asked of
    the origin as a HEAD with the client's headers and query, which
    weighs its range and conditions; unless that is an object's bytes of
    more than a block with an ETag, the GET is sent on whole. Larger
    bodies go a block at a time, each a GET with the client's headers
    but for its range and conditions, at the HEAD's ETag, under the
    HEAD's status and lines; a range the origin's HEAD ignored is
    weighed as S3 weighs it.
  - **Conditions on a hit** are weighed as S3 weighs them (RFC 9110,
    13.2.2): `If-Match` and `If-None-Match` on the ETag, and, where no
    ETag condition of its kind was given, `If-Unmodified-Since` and
    `If-Modified-Since` on the object's `Last-Modified`. One that does
    not hold sends the read to the origin, which answers its 412 or 304
    itself.
  - **A write under a customer's key** is never kept: the cache cannot
    read it back without the key. **A relayed call is sent once**
    (`Options::once`): its client decides whether to try again, and is
    told what the origin answered the first time, an error inside a 200
    included; and no checksum is added to a client's PUT.
  - **No request id is made up.** An answer the origin gave carries the
    origin's `x-amz-request-id`; a hit, which no request to S3 answered,
    names none, rather than one S3 never gave.
  - **A body longer than a block is relayed as it arrives** (`stream.rs`):
    a PUT, a part, any call sent on whole. The call is sent at once with
    its length and `Expect: 100-continue`; `longshore_http_client` takes
    its body in pieces fed as they fill (`Request::with_body_stream`,
    `Client::feed`, `Client::taken`), and `longshore_s3::S3::forward`
    passes them on (`S3::feed`, `S3::taken`, `S3::continued`). The cache
    receives a block at a time into at most `serve.stream_chunks`
    chunks, feeds each, and takes the next once the origin's store sent
    one: memory a call is bounded whatever the body's length. A client
    that asked for `100 Continue` is told it once the origin said it; a
    refusal on the head is then the client's answer before it sends
    anything. One that did not ask is answered once the rest of its body
    was read and let go of, its connection kept. Such a body is never
    kept: a PUT forgets its key, a part its upload. The ring of chunks
    a connection is the cache's own (`rings`), so that a connection's
    state stays small.
  - **Still open:** when a cache's bucket has another name at the origin,
    a document passed on whole names the origin's bucket.
  - **Verified** by `tests/transparent`: each call of S3's object API,
    with every header S3 takes, sent to the origin directly on one
    simulated backend and through the cache on another, under each mode,
    on a miss and on hits from memory and disk; the answers held line for
    line and byte for byte, and the requests the origin heard compared
    header for header. The in-tree origin answers as S3 does where the
    comparison needs it: conditions, overrides, parts, delete markers,
    SSE-C, tagging, error documents, open and suffix ranges and 416.
  - **Settings** (`settings.rs`): every default a cache is planned with,
    44 of them, in one table with its unit and range; overridden by a
    `name = value` file and then by `LONGSHORE_CACHE_*` variables; an
    unknown name, a malformed or out-of-range value, a setting given twice
    or settings that contradict each other are refused, naming the setting
    and its source. `Settings::sizes()` gives the plan; `describe()` prints
    a settings file that reads back the same. The table is in
    `crates/longshore_s3_cache/docs/cache.md`.

### Consistency
- **A mode a prefix, stated.** `immutable`: a path once known is never
  asked about again. `through`: the same, and correct while every writer
  writes through the cache, since a write and the reads of its key meet at
  one owner, which forgets the path before it answers the write. `ttl(d)`:
  a hit on a path last confirmed more than `d` ago first asks the origin
  (a HEAD; its ETag and size the same as those held confirm, anything
  else forgets; as built below, the HEAD carries no `If-None-Match`).
  Under `through`, a shard that restarts with its disk tier kept confirms
  each kept path once the same way before its first hit, since a client
  may have written directly while it was down.
  `validate`: every hit asks first. A prefix with no mode is not cached:
  its requests are relayed.
- **What a mode cannot see is said.** In `immutable` and `through` an
  object rewritten around the cache is served as it was until a fill of
  one of its blocks gets a 412. That is the contract of those modes, and
  the reason the mode is chosen a prefix and not defaulted.

- **As built (tasks 4.1–4.3): the modes in serving.** A table of rules
  `ORIGIN:PREFIX MODE` (`immutable`, `through`, `validate`, `ttl=30s`), the
  longest prefix deciding (`modes.rs`), installed with `Cache::with_modes`;
  a cache with no table keeps every key under `immutable`, as before.
  - **A hit** under `immutable` asks nothing; under `through` nothing but
    once after a restart (a path restored from the log has
    `confirmed_ns = 0`, which every mode but `immutable` confirms first);
    under `ttl` it confirms once the period has passed, on the cache's own
    clock; under `validate` always. A confirmation is one HEAD a path
    (`Fills::confirm`, joined like a sight): the same object confirms and
    the period starts again; another is learned and the read starts over;
    anything else fails the read, so cached bytes are never served on
    their own. The HEAD carries no `If-None-Match`, which `longshore_s3`
    cannot send: a HEAD has no body either way, and its ETag and size
    answer the same question.
  - **A key under no rule** is relayed without caching (`pass.rs`): one
    HEAD for the conditions and the range, then each block fetched into a
    chunk under `If-Match` on that ETag, sent and released, nothing
    entered; writes and listings under no rule keep and learn nothing.
  - **A write and the reads of its key meet in one place.** The path is
    forgotten, or replaced by the version just written, before any
    write's answer goes out, an unknown outcome forgetting it. While a
    write that changes a key is at the origin, a read of that key is
    relayed without keeping. At the write's answer every first sight of
    the path in flight is spoiled (`Fills::spoil`): its answer is not
    learned and its requests start over, which closes the race of a HEAD
    sent before the write landed. Two writes of one key at the origin
    together keep nothing, since which landed last is unknown; a listing
    that comes back after a write was answered learns nothing.
  - **The notice of a direct write**: `POST /<bucket>/<key>?x-longshore-notice`,
    signed with a write grant, makes the cache forget the path and answer
    204, and is never relayed (S3 refuses such a POST, so a notice that
    goes to the origin by mistake does nothing). It is the call group 5's
    client sends.
  - **Left open:** the mode file is read once at build; the uncached relay
    fetches one block at a time; a read while a PUT's body is still
    arriving is served from the cache, the write counting as in flight
    from its relay on.

- **As built (tasks 4.4, 4.5, and what they found).** The equivalence
  check (`tests/common/equiv/`, seeded in `tests/sim/equiv.rs`, fuzzed as
  `cache_equiv`) holds every read to one version the origin's history
  and its prefix's mode allow, across writes through and around the
  cache, evictions to a disk tier, real restarts on the same files, and
  faults; the exploration of the modes (`tests/explore/modes*.rs`) places
  writes through and around the cache anywhere around two clients' reads,
  with the deliberate bug `cache_write_not_forgotten`. They found:
  - **`validate` served a version older than the read**: a hit joined a
    confirmation sent before the object changed. A request now joins a
    question still waiting its turn, and one already sent only if its
    mode accepts an answer stamped at that send (`modes::sent_from`:
    never under `validate`, within the period under `ttl`, always under
    `immutable` and `through`); sights follow the same rule. With several
    questions about one path possibly out, an answer for a version the
    path has since left forgets the path unless it equals what is known
    now, so no request is served a version its own question did not see.
  - **Confirmations were stamped when the answer came**, stretching `ttl`
    by a round trip: `confirmed_ns` is now the HEAD's send time, for
    sights too. Writes relayed through the cache and listings still stamp
    at their answer (a write around the cache during a PUT may be missed
    a round trip longer than the period): left open.
  - **The books flagged a closing slot** that rightly waited for its call
    at the origin; the audit now accepts it.
  - **A request short of a memory chunk was answered 503**, as when every
    victim is still being written to disk: it now waits for a chunk
    (reads retried at each poll, a PUT's body left in the socket in a
    state of its own), and is answered 503 `SlowDown` only past the
    answer's bound, which also ends a wait no chunk can end.

### Cluster
- **Rendezvous hashing of (origin, key) over the shards**, a shard being
  (node, core). One owner a key: fetch-once and the order of a write and
  its reads are local to it.
- **A request at the wrong shard is relayed.** Each shard listens on the
  shared port, on a port of its own, and on a Unix-domain socket of its
  own. A shard that does not own a key forwards the request to the owner's
  own port (Unix-domain on the same node) and passes the answer through
  its own buffers: one copy and one hop, correct for any S3 client. A
  client that knows the map connects to the owner and pays neither.
- **Membership is a list or a name.** A list in the configuration, or a
  DNS name whose records are the nodes: a Kubernetes headless service, so
  that the orchestrator scales the cache and nothing is reconfigured (the
  user, 2026-11-30). The name is resolved with `longshore_dns` on the
  ring, on the cache's schedule whatever the records' lifetimes say
  (principle 6). A node's shards (its cores and their ports) are asked of
  the node, so nodes of different sizes mix, and a node that does not
  answer yet is left out: readiness needs no second mechanism. A change
  moves only the keys whose owner changed; they fill again. Nothing is
  handed over between nodes. No Kubernetes API is called and no dependency
  is added.
- **A write falls back too.** The longshore client sends a write to the
  origin itself when the owner cannot take it, so that the cache is never
  in the way of a write either. Under `through` that is a write around the
  cache, so the client keeps the keys it wrote so (a bounded table), reads
  them from the origin, and tells the owner to forget them when it answers
  again. Another client can read the old object from a live owner until
  that notice arrives: that window exists only when one client is cut off
  from an owner others still reach, and the mode's documentation says so.
- **The cache is never in the way.** A shard that cannot reach the owner
  answers 503, which S3 clients retry; the longshore client goes to the
  origin itself after a deadline (spec `high-level-client`).
- **As built (task 5.1): the map.** `longshore_s3::shards` holds it, so
  that the client computes the same owner as every node: up to 64 nodes
  of up to 64 cores, each with its name, its address if known, its
  ports, the first core's first, and whether it is leaving. The owner of
  (bucket, key) is the node with the highest score of a hash of the key
  mixed with the node's name, then the core of it scored the same way:
  rendezvous at both levels, so a node that leaves moves only its own
  keys and a node's cores split its keys evenly. A node leaving owns
  nothing. Its version is a hash of what decides ownership, the same on
  every node that holds the same map whatever the order of its nodes.
  The map is told as text, `shards 1 <version>` and a line a node:
  `node <name> <address or -> <leaving> <ports>`, `-` being the address
  the answer came from. A node's `Refresher`, a thread of its own, asks
  each node listed, or each address its name resolves to (through
  `longshore_dns`, on the refresher's schedule whatever the records'
  lifetimes), for `GET /?x-longshore-shards` once a round, puts
  what answered within the round together with itself, and publishes the
  map to a `Membership` the node's cores share. A core looks at a count
  once a poll and copies the map under a lock only when it changed: no
  lock on a request's path. A name that does not resolve keeps the last
  map. `GET /?x-longshore-membership` tells the whole map, with each
  node's address, so that a client routes. The membership call is
  signed and authorized as any request is; `GET /?x-longshore-shards`
  needs no signature (`cluster_calls`).
- **As built (task 5.2): the relay.** A request for a key another shard
  owns is relayed, after it was authorized: its head copied to the
  connection's answer buffer with one more line, `x-longshore-hop: 1`,
  and sent to the owner's own port, or, for another core of the same
  node, to its Unix-domain socket (`<dir>/longshore-<core>.sock`, which
  each shard also listens on); then what came of the body with the head;
  then the rest of the body a block at a time through one chunk; then
  the owner's answer back the same way, its head through the answer
  buffer. One operation at a time, each a step of a small state machine
  that the connection's bound covers. A client that asked for
  `100 Continue` is told the owner's, so that a write the owner refuses
  on its head is refused before any of its body is sent. An answer of no
  declared length runs until the owner closes, and the client's
  connection closes after it. The mark is never sent to the origin, and
  a marked request is served where it arrives, whoever owns its key by
  that shard's map, so that no request goes round while two nodes' maps
  differ; one the shard does not own is read without being kept
  (`uncached`), so that no copy is held where the owner's writes do not
  reach it. An owner that cannot be reached, or whose address is not
  known, is answered 503 `ServiceUnavailable` at once, the connection
  kept; once the owner's answer began, or the client's body was being
  read, a failure closes the connection instead. A relay that failed
  closes its socket, which ends what it has in flight, and lets go of
  its chunk only once nothing receives into it or sends from it: the
  books check this (`a relay to an owner and its connection disagree`),
  and seeded resets, refused connects, short sends and partial receives
  over the Unix path find nothing held and no answer corrupted. The
  relays are kept in a table beside the connections, as the chunks of
  streamed bodies are, so that a connection stays small. What comes in
  on the Unix-domain socket is served in the clear even by a cache that
  serves TLS: it never left the node.
  - Not yet: a relay between nodes of a cache that serves TLS. Such a
    cache never sends a client's request on in the clear; it answers a
    request for a key another node owns 503 at once. The longshore client
    routes to the owner itself and is not affected; an S3 client that
    does not route reads only the keys its node owns. See Open Questions.
- **As built (task 5.4): the client's routing.** `Builder::cache` takes a
  `CacheSetup`: the cache's nodes (a list, or a name and the port they
  share), its bucket, its region, the keys of its table the client signs
  with, a deadline (200 ms) and how often the map is asked for (5 s). Each
  I/O thread then keeps a second store beside the origin's, for the
  cache: path-style, one attempt an operation, as many connections again,
  each operation aimed at the shard that owns its key (`S3::aim`: an
  address, and a host id the HTTP client keeps its connections apart by,
  a hash of the address, so that connections to many shards share one
  pool). The map is a `Membership` (moved to `longshore_s3::membership`,
  shared with the cache) that one more thread learns: `GET
  /?x-longshore-membership` of each listed node, or of each address a
  name resolves to, in turn, signed as any request, on the client's
  schedule; a node's `-` is the address it was asked at. A fetch, a stat,
  a `head`, a `get`, a store, an erase and a `put` go to the owner;
  uploads in parts and listings go to the origin. An operation the shard
  could not take (no connection, 503, nothing sent) goes to the origin at
  once in the same buffer; a fetch or a stat the shard has not answered
  by the deadline is cancelled (`S3::cancel`, which ends it only once the
  kernel has let go of its buffer, never retried) and then goes there; so
  does a store or an erase not yet sent by the deadline (`S3::is_sent`);
  a `head`, a `get` and a `put` take the deadline as their own, within
  the caller's, and their report says whether anything was sent. A write
  sent and not answered is the caller's unknown outcome. A key written at
  the origin is kept in the thread's table of 256 (`Route::untold`), read
  from the origin while it is there, and told to its owner (`POST
  /<bucket>/<key>?x-longshore-notice`, up to four at once, each round)
  until the owner answers 2xx; a write through the owner takes the key
  out. A table that is full sends every read of the thread to the origin
  until a notice makes room. Tested in the simulator against an origin and
  a shard of other bytes under the same keys (`client_routed`: the owner
  answers; an owner that cannot be reached, answers 503 or stalls past the
  deadline; a write around a down owner told afterwards; no shards), and
  on the kernel's sockets against a node of two cores
  (`longshore-cached`'s own tests): every key read at its owner,
  none relayed between cores, and the origin at once once the node is
  gone. Found by that test: the node matched only
  `/?x-longshore-membership`, and a signed request writes the query as
  `x-longshore-membership=`; both are taken now. The only hand-off between
  threads is the map, model-checked in `client_model`
  (`model/membership.rs`).
  - The map thread wakes on its own period, so a client dropped waits up
    to that period for it to end.
- **As built (task 5.5): a simulated cluster.** `tests/sim/world.rs`
  plans four nodes of one shard each, their refreshers, an origin, a
  nameserver, a routing client and plain clients on one `SimIo`
  (`cluster_world`): the nodes find each other by a name and every client
  reads correctly, a routing one with no relay; a node added to the name's
  records takes its keys and one removed gives them up; a client cut off
  from an owner (`SimIo::cut`, a partition: a connect across it is never
  answered, a connection across it reset; `SimIo::heal` mends it) reads
  and writes at the origin and tells the owner afterwards; nodes whose
  maps differ while one is cut off from another answer every read
  correctly; and seeded short sends, short receives and delays. Found by
  it, both in the learning of the map:
  - A refresher sent every node's request as the same host of its HTTP
    client, whose pool reuses an idle connection by host: a request for a
    node added went over a connection kept to another, which answered.
    The map kept a node removed and missed one added; on Kubernetes,
    nodes added saw only the nodes that were there before them. Each
    node's requests are now their own host (`shards::host_id`, a hash of
    the address), in the refresher, the client's routing and its learner.
  - A node cut off, whose connects are never answered, held the
    refresher's connections for good: later rounds asked nobody and the
    map shrank to the node itself, healed or not. A round's asks now last
    the round at most, and those not answered are cancelled as it ends.
- **As built (task 5.7): two nodes explored.** `tests/explore/cluster.rs`:
  a client asks node A for a key node B owns while either node's map may
  change between any two ticks, A's to own the key and B's to have A own
  it, so that for a while each may think the other owns it. Every
  request ends once, with the object or a 503 whole; a request is
  relayed at most once (counted at the network, through other addresses
  of the nodes' listeners: an explored build has no counters); both
  nodes' books agree; nothing is left. 42,601 states within two
  departures without faults, reaching a relay to the owner and one while
  the maps disagree; 5,909 with a reset or a refused connect. Bounded so
  (the stateright author's advice, 2026-12-02: bound the space, and leave
  out what only records history): at three departures and one with a
  fault it took 500 s of the cores the other explorations of the binary
  run on, and on Linux the exploration of fills, which needs 200 s alone,
  ran out of its 900. Its deliberate bug, a relay whose mark is not heeded
  (`cache_hop_unmarked`), is found: the request goes round. The loom
  models: the map shared by threads (`longshore_s3`'s `client_model`,
  `model/membership.rs`), and the stop (`cache_model`, from group 3);
  the client's fallback and its table of written keys are one I/O
  thread's each, and hand nothing between threads.
- **As built (tasks 5.6 and 5.8): on Kubernetes.** `deploy/cache/`: an
  image built from the checkout; a headless service and a StatefulSet of
  pods of two cores, found by each other through the service's name, a
  volume per pod and a grace period above the leave and the stop; a
  RustFS origin; readers that count whole bodies; and the runs that scale
  the set up and down (`scale.sh`) and roll it twice (`roll.sh`) under
  them. On OrbStack's Kubernetes on `io_uring`: 191,381 whole reads while
  scaled 3, 5, 2, 3 and 159,246 over two rolling updates, none failed; a
  stop took 8.2 s, the leave of 8 s and a save of under 230 ms; a start
  served within 35 to 70 ms with every saved block back and nothing
  fetched again (`bench/results/cache-k8s-orbstack.md`). Found by the runs:
  the host shared by every node's request (above, task 5.5); a pod scaled
  away kept in the service's records while it stopped
  (`publishNotReadyAddresses`, now off; the leave is above the records'
  lifetime); and, on `io_uring` only, a read relayed between two cores of
  a pod answered with a head and no body, since the owner sent the body in
  place, which Linux refuses on a Unix-domain socket. A connection from
  another core is sent to with an ordinary send; the simulator now refuses
  an in-place send on a Unix-domain socket as Linux does, which three of
  the relay tests fail without the fix; and the program's own tests have one of
  the node on `io_uring`, run on Linux.
- **As built (task 5.3): the program.** `longshore-cached`, a binary of
  `longshore_s3_cache` (`src/bin/longshore-cached/`; first a crate of its
  own, folded in so that there is one cache crate), reads one file: its own lines (`cached.<name>`) and the cache's settings,
  every other line, its own lines blanked so that a refusal names the
  right line. Each core's thread is pinned if told, builds its backend
  from the settings' plan with the origins' TLS buffers and resolvers
  added past it, opens its disk tier and waits for it before it listens
  (what a stop before saved is then on disk, so a request that comes at
  once is a disk hit, not a miss), and listens on its own port, the
  shared one and its Unix-domain socket. A stop (`SIGTERM`, `SIGINT`)
  marks the node leaving in its map, which its shards also tell when
  asked for their shards, so that every node moves its keys away at its
  next round; after `cached.leave_wait` every shard's `Stopper` is
  pulled, and once a shard has stopped serving it saves its memory tier
  if `store.save` is set, told to end the save at `cached.stop_timeout`.
  A shard whose backend fails ends alone and the others serve on: tested
  with a backend made to fail on one core, whose keys the other then
  answers 503 at once. Tested on the kernel's sockets in process: a node
  of two cores serving every key on every port, a stop that saves and a
  start that serves every saved block from memory with the origin gone,
  and two nodes of which one leaves and is heard leaving before it stops.
  - Found by that test: the disk tier's log kept no lines describing an
    object, so a start that took a log back had to ask the origin about
    each object before serving it, and could serve none while the origin
    was down, under `immutable` too. A path's entry now carries its lines
    (log format 2; a log of format 1 is not taken back, and the tier
    starts cold once). Lines a run cannot keep, as its room is smaller,
    leave the object to be described by the origin as before.

### Verification
Four checks, each in place before the code it checks (the user,
2026-11-30), and each catching what the others cannot:

| Check | Finds | Blind to |
|---|---|---|
| Simulation with faults (`SimIo`, seeds, trace hashes, the check at rest, the equivalence fuzzer) | wrong behaviour on the orders and faults a seed happens to draw, over long runs | orders no seed drew |
| Stateright explorations of the real code (`scripts/test-explore.sh`) | every order of completions and every placed fault within small bounds | anything past the bounds; other threads |
| Loom (`scripts/test-model.sh`) | interleavings of threads over shared state | everything on one thread, which is most of the cache |
| `cargo-mutants` (`scripts/test-mutants.sh`) | code the other three run but do not check: a comparison that could be flipped with every test still passing | nothing about the code; it measures the tests |

- **What the checks found in group 0, before any tier.** The merge audit
  of the first exploration with faults: bytes behind a request head, which
  the cache never reads again, told apart two states that behave alike, so
  a cache now names exactly the bytes it will read again
  (`Cache::live_spans`) and the simulator's digest leaves its buffers out.
  The loom model: a thread that merely polls may miss, for a moment, a
  stop another thread has finished asking for, under the model checker's
  reading of the orderings; so the promise is the narrower one a cache
  relies on (the thread the stop wakes finds it) and is checked as such.
  The first deliberate bug chosen (a short send counted as the whole
  answer) left a client waiting for ever, and a run that never ends is
  found as "does not finish", late; the bug kept (the rest of an answer
  sent again from its start) is found by the first property in
  milliseconds.
- **The cache gives loom little to do, on purpose.** A shard shares
  nothing, and `Cache` is neither `Send` nor `Sync`, checked at compile
  time. What a second thread can reach is listed and modelled: the
  membership a node's shards read, the stop signal, counters read from
  outside, and in the client the shard map, the fallback and the table of
  keys written directly.
- **Two kinds of mutant.** The deliberate bugs under
  `--cfg longshore_mutant` prove that each exploration can fail: one
  chosen bug each. `cargo-mutants` generates the rest mechanically and
  asks whether any test notices. A survivor fails the run or is listed
  with a reason; exclusions name a function or pattern, never a module.
- **Cost kept in hand.** `cargo-mutants` rebuilds and reruns the tests for
  each mutant: a pull request runs the mutants of its changed lines
  (`--in-diff`), the full run closes a group of tasks, sharded if it grows
  long. A mutant is run against the mutated crate's ordinary tests with
  the simulator; the explorations and the loom models are not rerun for
  each mutant, as each is a build of its own and minutes long.
- **A hang is a finding.** Everything in the cache is bounded, so a mutant
  that makes a simulation run past its time limit has removed a bound no
  test asserts. It fails the run like a survivor.
- **Nothing of the tool in the tree but its configuration.** The tool is
  on the developer's machine already (27.1.0) and installed at a pinned
  version in continuous integration. Its settings and exclusions are
  `.cargo/mutants.toml`; exclusions are patterns there with a reason each,
  not `#[mutants::skip]`, which would add a crate to the manifests. Its
  output directory is ignored by git. Principle 7 is about the data path,
  and this is not on it.

## What is measured, and against what
The draft's model (`s3-cache-model.py`) gives, for a small GET on bare
metal: a hit at 0.05 ms at the median and 0.6 ms at the p99, against S3's
25 and 105. Those are estimates. The change is done when
`bench/results/` holds, from the DGX pair and from an in-region AWS pair:
a hit's time for 4 KiB, 64 KiB and 1 MiB from memory and from disk, at
p50, p90, p99 and p99.9; hits a second a core; CPU a GB served; a miss's
time through the cache against the origin directly; and the same after a
restart with the log.

## Risks / Trade-offs
- **The gain depends on reads being repeated** (the draft's section 4: the
  p99 moves only once fewer than 1% of reads miss). The target workload is
  read-only analytics over files written once (the user, 2026-11-30), where
  the same files are read by many queries and nodes → no gate before
  building; the hit ratio is measured with the cache itself (task 6.3).
- **One GET a block costs requests** ($0.42 a TiB at 1 MiB) and a first
  byte each → a larger block where the workload reads large runs; one
  response into several chunks is Later.
- **Stale reads in `immutable` and `through` when a writer goes around**
  → modes are per prefix and explicit; `validate` and `ttl` exist; the
  equivalence fuzzer writes around the cache in every mode and checks
  exactly what each mode promises.
- **A cache's own keys are one more secret to keep** → the key file is
  reread, a key can be removed without a restart, and a request is never
  served on the network's word alone.
- **A relay doubles the bytes moved for clients that do not route** → the
  longshore client routes; relays are counted so the cost shows.
- **A write that falls back goes around the cache** → the writer reads
  its own keys from the origin and tells the owner; a restarted shard
  confirms what it kept; what is left is the window for other clients
  during a partition, stated in the mode's documentation and exercised by
  the equivalence fuzzer.
- **Scaling moves keys, and moved keys are cold** → rendezvous hashing
  moves only the departing or arriving node's share; scale in steps.
- **A stop that saves takes seconds, and an orchestrator may not wait** →
  the bound is configured below the grace period, the order keeps the
  best first, and a kill in the middle keeps what was logged.
- **A node away for an update has its keys filled elsewhere, and returns
  with blocks that may be stale** → the modes decide, as after any
  restart; nothing is served on the strength of having been saved.
- **Drive tails under demotion** → demotions are batched off the read
  path and capped; measured with fills and hits together.

## Migration Plan
Additive. Nothing existing changes behaviour: the client's routing is off
unless shards are given. Built in the order of `tasks.md`, each group
ending green in the simulator before the next.

## Later
- Objects below a block packed into log-structured chunks.
- Blocks sealed once at fill, for end-to-end encryption at plain cost (the
  draft's 3.8, case 2).
- One origin response received into several chunks with progress, for
  larger GETs and for sending a block on before it is whole.
- A second owner for hot keys, and reads raced across the two.
- Google Cloud Storage as an origin; presigned URLs; `aws-chunked` bodies.
- Invalidation from the origin's event notifications.

## Open Questions
- Settled by the user on 2026-11-30: no trace gate; reads and writes
  both matter, a write filling the cache; a headless service for
  membership; writes fall back to the origin as reads do.
- How relays between the nodes of a cache that serves TLS are protected
  (task 5.2): TLS on the relay itself (a TLS client in the relay, the
  owner's own port taking it), or a network between the nodes that is
  already protected (IPsec packet offload, as task 6.2 measures), the
  relay then going in the clear to a port of its own. Until decided,
  such a relay is answered 503.
