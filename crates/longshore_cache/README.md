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

## Settings

`longshore_cache::settings` holds every count, size and bound a cache is
planned with, each at the builders' default unless a settings file or
the environment overrides it:

```rust,ignore
let settings = Settings::defaults()
    .with_file(&std::fs::read(path)?)?       // `name = value` lines, `#` comments
    .with_env(std::env::vars_os())?;         // LONGSHORE_CACHE_<NAME>, over the file
let (limits, config) = CacheConfig::plan(settings.limits(base), settings.sizes())?;
print!("{}", settings.describe());           // every setting, as a settings file
```

The environment wins over the file: `LONGSHORE_CACHE_FILLS_IN_FLIGHT=16`
sets `fills.in_flight`. An unknown name, a malformed value, a value out of
range, a setting given twice, one given while the setting it needs is off,
and settings the plan would refuse together are refused, naming the
setting and the line or the variable. `Settings::describe` writes every
setting with its value, default, unit, range and source, as a file that
reads back to the same settings. Bytes take `KiB`, `MiB`, `GiB` and `TiB`;
durations `ms`, `s`, `m` and `h`.

| name | default | unit | range | what it sets |
|---|---|---|---|---|
| `serve.connections` | 1024 | count | 1 to 4294967295 | client connections served at once |
| `serve.window` | 4 | count | 1 to 16 | pieces of one answer's body on their way at once |
| `serve.stream_chunks` | 4 | count | 2 to 16 | chunks a body of more than a block holds while it is relayed as it arrives |
| `serve.head_timeout` | 20s | duration | 1ms to 24h | how long a request's head may take to arrive whole |
| `serve.answer_timeout` | 20s | duration | 1ms to 24h | how long a send of an answer may go without a completion |
| `serve.tick` | 10ms | duration | 1ms to 24h | how often the cache tells its origins the time and looks at its bounds |
| `serve.tls` | false | flag | true or false | serve TLS 1.3 to every client |
| `tls.buffer` | 64KiB | bytes | 33324 to 4294967295 | each of a connection's two TLS buffers, when the large class is the cache's |
| `store.memory_chunks` | 1024 | count | 1 to 4294967295 | chunks of the memory tier, one block each |
| `store.paths` | 16384 | count | 1 to 4294967295 | objects known at once |
| `store.key_max` | 1KiB | bytes | 1 to 1KiB | the longest object key cached |
| `store.headers_max` | auto | bytes | 0 to 60KiB | bytes of the headers describing an object kept for each path; `auto`: 4KiB, or what an answer buffer holds beside its own fields if less |
| `store.block` | 1MiB | bytes | 64KiB to 16MiB, a power of two | bytes of a block, and of a chunk |
| `store.disk_chunks` | 0 | count | 0 to 4294967295 | chunks of the disk tier; 0 for none |
| `store.drives` | 1 | count | 1 to 4294967295 | cache files of the disk tier, one a drive |
| `store.disk_reads` | 16 | count | 1 to 4294967295 | reads of the disk tier in flight at once |
| `store.disk_writes` | 8 | count | 1 to 4294967295 | writes to the disk tier in flight at once |
| `store.log` | false | flag | true or false | keep a log of the disk tier, to find its blocks after a restart |
| `store.log_most` | auto | bytes | 0 to 18446744073709551615 | the length past which the log is rewritten; 0 for never; `auto`: sixteen blocks |
| `store.log_scan` | 256 | count | 1 to 4294967295 | chunks a rewrite of the log looks at in one poll |
| `store.save` | false | flag | true or false | keep room on disk to save the memory tier at a planned stop |
| `store.seed` | 0 | count | 0 to 18446744073709551615 | what the store's tables hash with |
| `fills.in_flight` | 8 | count | 1 to 4294967295 | fetches from the origins in flight at once |
| `fills.room` | 8 | count | 0 to 4294967295 | fetches that wait for one in flight to end |
| `fills.races` | 2 | count | 0 to 4294967295 | second fetches of slow ones in flight at once |
| `fills.waiters` | auto | count | 1 to 4294967295 | requests waiting for fetches at once; `auto`: `serve.connections` times `serve.window` |
| `fills.attempts` | auto | count | 1 to 4294967295 | requests sent to the origin for one fetch; `auto`: as many as the origin's store sends |
| `fills.timeout` | 0s | duration | 0s to 24h | how long each request to the origin may take; 0 for the store's own bound |
| `fills.seed` | 0 | count | 0 to 18446744073709551615 | what spreads the claims' keys |
| `origins.count` | 0 | count | 0 to 65535 | origins, each an S3 store |
| `origins.connections` | auto | count | 1 to 1431655765 | connections of each origin's HTTP client; `auto`: `origins.requests`, a connection a request |
| `origins.requests` | 64 | count | 1 to 4294967295 | operations each origin's store takes at once: the fills' and the relayed calls |
| `uploads.count` | 4 | count | 0 to 4294967295 | multipart uploads whose parts are kept at once |
| `uploads.parts` | 16 | count | 0 to 10000 | parts kept of each upload |
| `uploads.timeout` | 1m | duration | 1ms to 24h | how long a kept upload may go without a part or its end |
| `keys.count` | 64 | count | 1 to 4294967295 | access keys the key table holds |
| `keys.grants` | 16 | count | 1 to 4294967295 | grants of each key |
| `keys.id_max` | 128 | bytes | 1 to 128 | the longest access key id |
| `keys.secret_max` | 128 | bytes | 1 to 128 | the longest secret |
| `keys.prefix_max` | 1KiB | bytes | 0 to 65535 | the longest prefix a grant names |
| `keys.file_max` | 64KiB | bytes | 1 to 4294967295 | the longest key file read |
| `keys.reread` | 1m | duration | 1ms to 24h | how long after one read of the key file the next starts |
| `modes.rules` | 64 | count | 1 to 4294967295 | rules the mode table holds |
| `modes.prefix_max` | 1KiB | bytes | 0 to 1KiB | the longest prefix a rule names |


See `docs/testing.md` for how to run each check.
