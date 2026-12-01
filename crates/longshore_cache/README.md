# longshore_cache

A cache for S3, written against longshore's `Io` trait: a `Cache` set that
is planned and driven like `longshore_tcp`'s `Net` and `longshore_file`'s
`Files`, so that one set a core shares one backend and one thread with the
files of its disk tier and the store of its origin.

The crate is being built in the order of
`openspec/changes/add-s3-cache/tasks.md`. What is here now is the frame
every later part goes into, and the four checks it is built under: a set
that listens, accepts, reads request heads and answers each request `503
SlowDown`, since it holds nothing yet; a stop asked from any thread; a
check of its own books; and its tests in the simulator, under the model
checker, under loom and under `cargo-mutants`.

`longshore_cache::store` is the storage half, built next: what the cache
knows of each object, the block table, a memory tier whose chunks are
buffers of the backend's block-aligned class, and a disk tier of cache
files opened for direct I/O, one a drive, with eviction and promotion by
a replaceable policy (CLOCK unless given another). A block read from a
drive is checked against the CRC-32C taken when it was written. With a
log, a store built on the same files after the process ended, in the same
boot, finds the blocks the last one wrote; after a reboot the tier starts
cold, unless the store was stopped as planned: a planned stop writes the
memory tier to disk and marks the log, and the start after it, in any
boot, has both tiers back. A log that has grown is rewritten while the
store runs, and nothing waits for that. The cache does not use the store
yet.

`longshore_cache::fill` is the filling half, begun. `Claims` is the table
by which a block no tier holds is fetched once however many requests need
it, each of them answered when the fetch ends. `Fills` are the fetches in
flight: a block is fetched through the origin's `longshore_s3` store on
the same backend, with one GET of exactly its bytes that names the
version by its ETag, into the memory chunk it is served from, and entered
only when the answer is that block; a path the cache does not know is
asked about first, with one HEAD; an object that changed or is gone is
forgotten with all the cache holds of it. As many fetches are in flight
as the fills are planned for, the rest waiting their turn in a bounded
room; and a block whose fetch runs longer than nine in ten of the latest
did is asked for a second time, the first of the two to end well being
the block. All of it is run against an origin that misbehaves, by seed.
The exploration comes next.

See `docs/testing.md` for how to run each check.
