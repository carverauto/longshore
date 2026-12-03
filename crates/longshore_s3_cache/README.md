# longshore_s3_cache

*Work in progress* 

This crate is:
- Early development
- Incomplete
- Changes nearly daily
- Not ready for any usage

A cache for S3, written against longshore's `Io` trait.

`longshore_s3_cache::store` is the storage half, built next: what the cache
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

`longshore_s3_cache::fill` is the filling half, begun. `Claims` is the table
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

`longshore_s3_cache::settings` holds every count, size and bound a cache is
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

## The program: `longshore-cached`

The cache as a program, a binary of this crate (`cargo build --release
-p longshore_s3_cache --bin longshore-cached`): one
thread a core, each pinned if told to, each with its own backend
(`io_uring` on Linux, `kqueue` on macOS, `epoll` when told to be portable),
its own cache, its own slice of memory and of each drive, and its own stores
of the origins. With more than one core, or other nodes, each core is a
shard: it owns the keys rendezvous hashing gives it, and relays the others to
their owner, over a Unix-domain socket within the node and over TCP to
another node. One more thread learns the cluster.

```text
longshore-cached /etc/longshore/cached.conf
```

### The file

One file holds the program's lines, `cached.<name> = <value>`, and the
cache's settings (`longshore_s3_cache::settings`: every other line, and
`LONGSHORE_CACHE_<NAME>` variables over them). `#` starts a comment.

```text
cached.name = cache-0                 # the node, as the cluster knows it
cached.cores = 4                      # one shard a core
cached.pin = 0                        # core k's thread on CPU 0 + k
cached.listen = 0.0.0.0:9000          # the port the node's cores share
cached.port = 9100                    # core k's own port is 9100 + k
cached.unix_dir = /run/longshore      # each core's Unix-domain socket
cached.cluster_name = cache.cache.svc.cluster.local   # or cached.nodes = a:9000, b:9000
cached.origin.0.bucket = data
cached.origin.0.host = s3.us-east-1.amazonaws.com
cached.origin.0.region = us-east-1
cached.drives = /mnt/nvme0, /mnt/nvme1
store.memory_chunks = 8192
store.disk_chunks = 1048576
store.drives = 2
store.log = true
store.save = true
```

| name | default | what it sets |
|---|---|---|
| `cached.name` | `node` | the node's name in the cluster's map |
| `cached.cores` | 1 | shards, 1 to 64 |
| `cached.pin` | `none` | the CPU core 0's thread is pinned to; core k's is that plus k (Linux) |
| `cached.listen` | `0.0.0.0:9000` | the port the node's cores share (`SO_REUSEPORT`) |
| `cached.port` | 9100 | core 0's own port; core k's is that plus k |
| `cached.bind` | `0.0.0.0` | the address each core's own port is bound at |
| `cached.unix_dir` | none | the directory of the cores' sockets, `longshore-<core>.sock`; without it, cores of one node relay over loopback TCP |
| `cached.portable` | false | `epoll` rather than `io_uring` on Linux |
| `cached.stop_timeout` | 20s | how long a stop may take, the memory tier's save among it |
| `cached.leave_wait` | `cluster_every + cluster_round` in a cluster, 0 alone | how long a node told to stop stays, announced as leaving |
| `cached.nodes` | none | the nodes of the cluster, each a shared port |
| `cached.cluster_name` | none | a name whose records are the nodes (a Kubernetes headless service) |
| `cached.cluster_port` | `cached.listen`'s port | the port the name's nodes share |
| `cached.nameservers` | `/etc/resolv.conf`'s | who resolves the cluster's name and the origins' |
| `cached.cluster_every`, `cached.cluster_round` | 5s, 1s | how often the nodes are asked for their shards, and how long a round may take |
| `cached.region` | `us-east-1` | the region clients sign their requests for |
| `cached.keys_file` | none | the key table clients are verified with; without it every request is trusted |
| `cached.modes_file` | none | the modes of the prefixes; without it every key is `immutable` |
| `cached.tls_cert`, `cached.tls_key` | none | PEM files the cache serves TLS with (`serve.tls = true`) |
| `cached.drives` | none | a directory on each drive of the disk tier, as many as `store.drives` |
| `cached.origin.<n>.bucket` | | the bucket, as clients name it and as the store knows it |
| `cached.origin.<n>.host` | | the store's host; `<bucket>.<host>` is asked unless `path_style` |
| `cached.origin.<n>.region` | | the region requests to it are signed for |
| `cached.origin.<n>.port` | 443, or 80 without TLS | its port |
| `cached.origin.<n>.tls` | true | ask it over TLS |
| `cached.origin.<n>.path_style` | false | the bucket in the path, not the host |
| `cached.origin.<n>.address` | resolved | its address, if it is not to be resolved |

The origins are asked with `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and,
for temporary keys, `AWS_SESSION_TOKEN`. `origins.count` is the number of
origins given unless the settings say it themselves.

### Starting and stopping

A shard opens its disk tier and waits for it before it listens: what a stop
before saved is then on disk, and comes back to memory as the shard serves.
`SIGTERM` or `SIGINT` announces the node as leaving (the other nodes move its
keys away at their next round, and its own shards relay them there), waits
`cached.leave_wait`, then stops every shard: no new connection is taken,
every answer under way is sent, and with `store.save` the memory tier is
saved to the disk tier, all within `cached.stop_timeout`. A second signal
stops at once. Each shard says what it did as it stops. A shard whose
backend fails ends alone; the others serve on, and the keys it owned are
answered 503 at once while the node runs without it.

Not yet: relays between nodes of a cache that serves TLS. Such a cache never
sends a client's request on in the clear, and answers a request for a key
another node owns 503.
