# longshore_s3_cache

A cache for Amazon S3 and S3-compatible stores, on longshore's I/O
backends: `io_uring` on Linux, `kqueue` on macOS, `epoll` when told to be
portable, and the deterministic simulator.

The cache answers S3's object API over HTTP/1.1, plain or TLS 1.3. It keeps
objects as blocks of one size in registered memory, sent to clients with
zero-copy sends straight from their chunks, and on drives read with direct
I/O. A block it does not hold is fetched once from the origin, with
`If-Match` on the version it knows, into the chunk it will be served from.
Writes are relayed to the origin and kept when the origin acknowledges
them. Each key prefix has a stated consistency mode (`immutable`,
`through`, `ttl`, `validate`), so what a hit promises is configured, never
implied. Several nodes form a cluster in which each key has one owning
core; membership is a list or a DNS name such as a Kubernetes headless
service.

It is built for analytics that reads the same objects many times and
writes far less.

## Two parts

- **`Cache`**, the library: a set planned and driven from the caller's own
  loop like `longshore_tcp`'s `Net` and `longshore_file`'s `Files`, on one
  backend and one thread, doing no I/O but through the `Io` trait. Its
  settings, every count, size and bound, come from
  `longshore_s3_cache::settings`.
- **`longshore-cached`**, the program, a binary of this crate: one thread a
  core, each with its own backend and its own `Cache`, sharing nothing on a
  request's path.

## Running it

```sh
cargo build --release -p longshore_s3_cache --bin longshore-cached
```

A node of one core, 4 GiB of memory in 1 MiB blocks, in front of one
bucket:

```text
# /etc/longshore/cached.conf
cached.listen = 0.0.0.0:9000
cached.keys_file = /etc/longshore/keys      # the keys clients sign with
cached.modes_file = /etc/longshore/modes    # the mode of each prefix
cached.origin.0.bucket = data
cached.origin.0.host = s3.us-east-1.amazonaws.com
cached.origin.0.region = us-east-1
store.memory_chunks = 4096
```

```text
# /etc/longshore/keys: id, secret, grants (origin:rights:prefix)
AKIACACHEREADER00001  wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY  0:r:
```

```text
# /etc/longshore/modes: origin:prefix, mode
0:  immutable
```

```sh
AWS_ACCESS_KEY_ID=... AWS_SECRET_ACCESS_KEY=... \
    longshore-cached /etc/longshore/cached.conf
```

The cache reaches the origin with the credentials in its environment.
Clients point an S3 client at port 9000, name the bucket `data`, and sign
for `us-east-1` with a key of the key table. `SIGTERM` stops the node.
[`deploy/cache/`](../../deploy/cache/) runs a cluster on Kubernetes.

## Documentation

- [`docs/cache.md`](docs/cache.md): what the cache is and is not, reads and
  writes, the consistency modes and what each cannot see, sizing,
  security, and running the program (every setting, the cluster, stop,
  save and restore, Kubernetes).
- [`docs/limits.md`](docs/limits.md): sizes, counts, what is refused, and
  what the cache does not do.
- [`docs/status.md`](docs/status.md): what is built and tested, what was
  measured and where the results are, and what is still open.

## Status

Built and tested in the simulator, explored with stateright, model-checked
with loom, and measured on a DGX Spark pair and on Kubernetes. Not yet
measured against Amazon S3, and its full mutation run is not yet made. Until
the change that builds it (`openspec/changes/add-s3-cache`) is done, the
crate is not published and not re-exported by `longshore`.
