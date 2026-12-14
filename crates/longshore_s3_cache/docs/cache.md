# The S3 cache

`longshore_s3_cache` is a cache for Amazon S3 and S3-compatible stores. It
answers S3's object API over HTTP/1.1, keeps what it reads in registered
memory and on drives read with direct I/O, and goes to the store behind it,
the origin, for what it does not hold. It has two parts: `Cache`, a library
set driven from the caller's own loop like `longshore_tcp`'s `Net` and
`longshore_file`'s `Files`, and `longshore-cached`, the program that runs
one `Cache` a core. This page describes what the cache does, the
consistency modes, sizing, security, and how to run the program. Its
limits are in [`limits.md`](limits.md) and what is built and measured is in
[`status.md`](status.md).

The design and its reasons are in
[`openspec/changes/archive/2026-12-04-add-s3-cache/design.md`](../../../openspec/changes/archive/2026-12-04-add-s3-cache/design.md);
the requirements are the `cache-*` specs in
[`openspec/specs/`](../../../openspec/specs/).

## What it is

- **A cache for read-heavy analytics.** The target is a workload that
  reads the same objects many times from many processes and nodes and
  writes far less. Reads are served from the cache, and writes through it
  fill it as misses do.
- **One shard a core.** Each core has its own backend (`io_uring` on Linux,
  `kqueue` on macOS, `epoll` when told to be portable), its own
  connections, its own memory, its own region of every drive, its own
  index and its own S3 stores of the origins. Shards share nothing on a
  request's path, and take no lock there.
- **Blocks of one size.** An object version is cached as blocks of
  `store.block` bytes (1 MiB unless set), block `k` being its bytes
  `[k * block, (k + 1) * block)`. Each block is in one chunk of the same
  size, in memory or on disk, never both.
- **A hit with no copy.** A block in memory is sent to the client with a
  zero-copy send straight from its chunk. A block on disk is read with one
  direct read into a memory chunk and sent from there. Over TLS a body is
  sealed from its chunk into the connection's TLS buffer, which is the one
  copy on the serving path.
- **A miss fetched once.** A block no tier holds is fetched once, however
  many requests need it, with one GET of exactly its bytes that names the
  version by its ETag (`If-Match`), into the memory chunk it will be served
  from. Every request waiting for it is answered when that fetch ends. A
  path the cache does not know is first asked about with one HEAD.
- **Writes relayed.** PUT, DELETE, copy, the multipart calls and listing
  are sent to the origin with the cache's own credentials, and the client
  gets the origin's answer. A body the origin acknowledged is kept as the
  new version's block, in the chunk it was received into.
- **Transparent.** A client pointed at the cache sees what it would see at
  the origin: every end-to-end header of a request reaches the origin, the
  origin's headers and error documents come back whole, and each object's
  describing headers are kept and served as the origin sends them. What
  the cache cannot keep whole it relays uncached; it never trims.
- **A cluster.** Each key is owned by one shard of the cluster, a core of a
  node, by rendezvous hashing. A request that reaches another shard is
  relayed to the owner. Membership is a list or a DNS name, such as a
  Kubernetes headless service.

## What it is not

- Not a durable store. The origin holds the truth; the disk tier promises
  warmth, never durability. A write is durable when the origin says so,
  and the cache makes writes no faster.
- Not correct for a bucket rewritten behind it without a stated mode. What
  a hit promises is the mode of its prefix (below), never implied.
- Not a file system, not a general HTTP proxy, and not HTTP/2.
- Not a cache for Google Cloud Storage. Its origins are S3 stores.
- Not published, and not in the `longshore` facade, until it is done
  ([`status.md`](status.md)).

## Reads

A GET or HEAD is verified first, then the object's path is looked up.

- A path not known waits on one HEAD to the origin, shared by every
  request that names it.
- With the object known, conditions are weighed against its ETag and
  `Last-Modified` as S3 weighs them; a condition that does not hold sends
  the read to the origin, which answers its 412 or 304 itself. The range
  is resolved, and a range past the end is answered 416.
- The body is taken a block at a time, up to `serve.window` blocks of one
  answer at once: each block is found in memory, read from disk, or
  fetched. The head goes out when the first block is in hand and the
  version is still the current one; otherwise the read starts over, at
  most four times. Blocks are sent strictly in order.
- A read whose fetch or question the origin refused is sent on to the
  origin whole, so the client gets the origin's own answer. A fetch that
  fails otherwise before the head went out is answered in S3's form: 503
  for what may go better when tried again, 500 for the rest. A failure
  after the head went out closes the connection: a client never gets bytes
  of two versions in one answer.

A fill is entered only when the origin's answer is that block: the status,
the `Content-Range`, the length and the ETag are checked, and the
CRC-64/NVME where the answer covers the whole object. An answer about
another version is never the block. An origin that says the object changed
(412, another ETag) or is gone (404) makes the cache forget the path and
everything it holds of it.

As many fetches are in flight as `fills.in_flight` allows, and
`fills.room` more wait their turn in the order they came; past that a
request is answered 503 `SlowDown`. A fetch that runs longer than the p90
of the cache's latest 64 fetches (half a second until 64 were measured) is
asked of the origin a second time, into a second chunk, up to
`fills.races` such second requests at once; the first of the two to end
well is the block.

Some reads are relayed whole and nothing of them is kept: a read of a
version, of a part, or with `response-*` overrides; and one with a
customer's key (SSE-C), a payer or an expected owner.

## Writes

- **PUT.** A body of a declared length of at most one block is received
  into a chunk and stored from it. When the origin acknowledges it with an
  ETag, that chunk is entered as block 0 of the new version, so the read
  after the write is served from the buffer the body arrived in. A body of
  more than one block is relayed as it arrives, with at most
  `serve.stream_chunks` chunks held, and is not kept.
- **Multipart.** An upload begun through the cache has its parts kept
  under it, up to `uploads.count` uploads of `uploads.parts` parts. A
  completion that names exactly the kept parts, each but the last a whole
  block, enters them as the new version. S3's smallest part is 5 MiB, so
  this needs a block of 8 MiB or 16 MiB. An abort, any other completion,
  or no part and no completion within `uploads.timeout` releases the parts
  and forgets the path.
- **DELETE and copy** forget the path (for a copy, its destination's).
- **Listing** (`list-type=2`) is relayed, and each listed object's ETag and
  size are learned, so a reader that lists first sends no HEAD before its
  first block. A listing learns only paths the cache knows already or has
  a free slot for, so a long listing never pushes out what is cached.
- **Every other call** (tags, ACL, versions, DeleteObjects, calls on a
  bucket, and so on) is sent on as the client made it and answered with
  the origin's answer whole. What it may change is forgotten once it is
  answered.
- **Sent once.** A relayed call is sent to the origin once. Its client
  decides whether to try again.
- A write under a customer's key is never kept: the cache cannot read it
  back without the key.

## Consistency modes

Each key prefix of each origin has a mode, and the mode says what a hit
promises. The longest prefix that matches a key decides.

| Mode | A hit asks the origin | Use it for |
|---|---|---|
| `immutable` | never | objects written once and never rewritten in place |
| `through` | only once for a path kept from an earlier run | objects every writer writes through the cache |
| `ttl=<period>` | when the path was last confirmed more than the period ago, and for a path kept from an earlier run | objects that may change, where staleness up to the period is acceptable |
| `validate` | before every hit | objects that change at any time; it saves the body's transfer and none of the origin's latency |

Asking is one HEAD a path, shared by the requests whose mode accepts its
answer. The same object confirms the path; another object is learned and
the read starts over against it; any other answer, or none, fails the read,
and the cached bytes are not served on their own.

A key under no rule of the mode file is not cached: its reads are relayed
through chunks let go of once sent, and its writes and listings keep and
learn nothing. A cache given no mode file keeps every key of every origin
under `immutable`.

`immutable` and `through` are the modes for the target workload.

### The mode file

One rule a line: `ORIGIN:PREFIX` and the mode, separated by spaces or tabs.
Blank lines, and lines whose first word starts with `#`, are skipped.

```text
# origin:prefix   mode
0:data/           immutable
0:data/live/      validate
0:tables/         ttl=30s
1:                through
```

The origin is its number, as in `cached.origin.<n>`. The prefix is the
bytes a key begins with, empty for the whole origin, with `%XX` for any
byte (a space, `%` itself). The mode is `immutable`, `through`, `validate`,
or `ttl=` and a whole number of `ms`, `s`, `m` or `h`, not zero. A prefix
of one origin given twice, a word out of form, or more rules than
`modes.rules` refuses the whole file. The program reads the file once, at
start.

### What each mode cannot see

- **`immutable`** never asks. An object rewritten or deleted around the
  cache is served as it was for as long as the cache holds its blocks. The
  change is found only when a block the cache does not hold is fetched:
  the origin refuses the fetch (412 or 404), the path is forgotten, and
  the read is answered from what is there now. A path kept from an
  earlier run is served without asking.
- **`through`** is `immutable` made correct for writes through the cache:
  a write and the reads of its key meet at the key's owner, which forgets
  the path, or learns the version just written, before the write is
  answered. With every writer writing through the cache, a read that
  starts after a write was answered never returns the object as it was
  before that write. What it cannot see is a write around the cache. A
  shard that starts with its disk tier kept confirms each kept path once
  before its first hit, since a client may have written directly while
  it was down. A client that wrote a key directly tells the owner with a
  notice (below); until the notice arrives, another client may read the
  object as it was. With the longshore client that window exists only
  when one client is cut off from an owner other clients still reach.
- **`ttl=<period>`** may serve an object up to the period after it was
  last confirmed, on the cache's own clock, counted from when the
  confirming HEAD was sent. A path learned from a write relayed through
  the cache, or from a listing, counts from the answer instead, so a write
  around the cache during such a PUT may be missed a round trip longer
  than the period. A path kept from an earlier run counts as past its
  period.
- **`validate`** sees every change a HEAD of the origin sees, at the cost
  of one round trip to the origin on every hit. When the origin cannot be
  asked, the read fails.

### In every mode

- A write relayed through the cache and the reads of its key meet at the
  key's owner. A read that comes while a write of its key is at the origin
  is relayed without keeping anything. Two writes of one key at the origin
  at once keep nothing, since which landed last is not known. A write
  whose outcome is unknown forgets the path.
- A read never returns bytes of another object, or of two versions in one
  answer. An object that changes while a multi-block answer is being
  filled ends that answer as failed.
- A path whose describing headers the cache has not seen (a body kept from
  a PUT or a multipart upload, an object learned from a listing) is
  confirmed with one HEAD before its first hit, so that the hit carries
  the origin's headers.
- An origin whose GET and HEAD give the same object different ETags caches
  nothing, and serves no wrong byte.
- When the origin cannot be reached, hits under `immutable`, `through`,
  and `ttl` within the period are still served; misses fail with the
  origin's error.

### The notice of a direct write

`POST /<bucket>/<key>?x-longshore-notice`, signed with a write grant of the
key, makes the cache forget the path and is answered `204 No Content`. It
is never relayed: S3 refuses such a POST, so a notice sent to the origin
by mistake does nothing. The longshore client sends it for every key it
wrote at the origin directly ([Clients that route](#clients-that-route)).

## Sizing

Every setting below applies to each core: a node of four cores has four
memory tiers, four sets of cache files and four sets of fills. The tables
of every setting, with defaults and ranges, are under
[Running it](#the-caches-settings).

### Blocks

`store.block` is a power of two from 64 KiB to 16 MiB, and a multiple of
the backend's block for direct I/O. It is fixed when the cache is built.

- An object smaller than a block takes a whole chunk. Small objects favour
  a small block.
- Each block of a miss is one GET to the origin, with its own time to
  first byte and its own request charge. Workloads that read large runs
  favour a large block.
- A multipart upload is kept only when every part but the last is exactly
  one block, and S3's smallest part is 5 MiB: a cache filled by multipart
  uploads needs a block of 8 MiB or 16 MiB.
- A PUT is kept only when its body is at most one block.

### Memory tier

The memory tier is `store.memory_chunks` chunks of `store.block` bytes,
buffers of the backend's block-aligned class. On `io_uring` they are
registered with the kernel, and `RLIMIT_MEMLOCK` must allow it.

A chunk is held while a send from it, a fill into it, or a disk read into
it is in flight, and a held chunk cannot take another block. Each
connection has up to `serve.window` blocks of an answer on their way, and
each fetch in flight holds a chunk, a raced one two. Give the memory tier
well above what is in flight at once. On the DGX pair, a cache of 64
chunks of 64 KiB serving 16 readers of 1 MiB objects (256 chunks in
flight) dropped blocks instead of moving them to disk, and 4% to 15% of
reads went back to the origin
([`cache-dgx-spark-pair-hits.md`](../../../bench/results/cache-dgx-spark-pair-hits.md)).

Eviction happens when a fill or a promotion finds the tier full: a batch
of victims named by the policy, up to eight and at most a sixteenth of the
tier. The default policy is CLOCK, a tier each. A victim is written to
disk only if it was hit since it was fetched, so a single scan does not
wear the drives; otherwise it is dropped.

### Disk tier

`store.disk_chunks` chunks (0 for none) striped over `store.drives` cache
files, one a drive, each core its own file on each drive
(`longshore-<core>.cache`). Chunk `c` is place `c / drives` of file
`c mod drives`, so a read of adjacent blocks reads every drive at once.
A file therefore holds about `store.disk_chunks / store.drives` blocks of
each core, and the whole size is reserved when it is opened, so that a
drive too small says so at start.

- Writes to the tier are demotions from memory, at most
  `store.disk_writes` in flight; past that a victim is dropped. Reads are
  at most `store.disk_reads` in flight. The DGX runs used
  `store.disk_writes = 32`.
- A block that is not the whole chunk is written up to a whole sector, not
  a whole chunk: an object of 1 KiB costs a 4 KiB write.
- Every block written has a CRC-32C, checked when it is read. A torn,
  lost or misdirected write, or a bit flipped on a read, ends as a failed
  read: the block is dropped and fetched again.
- A block read from disk is promoted to memory at its second read by
  default.
- With `store.log = true` the tier keeps a log (`longshore-<core>.log` on
  the first drive), and a restart of the process in the same boot finds
  every block the last run wrote. The log is not synced while the cache
  runs: after a reboot the tier starts cold, unless the cache was stopped
  as planned (below). The log is rewritten while the cache runs once it is
  longer than `store.log_most`.

With `store.save = true` the disk tier keeps room to save the whole memory
tier at a planned stop: blocks in memory and on disk together never exceed
`store.disk_chunks`. The disk tier then holds that much less cold data,
`store.log` must be on, and `store.disk_chunks` must be at least
`store.memory_chunks`.

### Paths and keys

`store.paths` is how many objects a core knows at once. Each path slot has
room for `store.key_max` bytes of key, 96 bytes of ETag and
`store.headers_max` bytes of describing headers, made at build: the cost
is `store.paths` times that room. A path that finds no slot evicts the
oldest path with no block in memory. An object whose describing headers do
not fit `store.headers_max` is relayed uncached with all of them.

### Connections

`serve.connections` is how many client connections a core serves at once.
Each has two small buffers (a request head in, an answer's head out; 16
KiB each in the program), and over TLS two buffers of `tls.buffer` bytes.
A request head must arrive whole within `serve.head_timeout`, which also
closes idle kept-alive connections; an answer must make progress within
`serve.answer_timeout`. Past either the connection is closed and all it
holds released.

### Fills and origins

`fills.in_flight` caps fetches from the origins, with `fills.room` more
waiting and `fills.races` second requests beside them. Size the cap from
the link's rate and the time of an unloaded fetch: enough fetches of one
block each to keep the link busy. Each origin's store must take at least
as many operations at once (`origins.requests`, 64 unless set) as the
fills may have at it, beside the calls relayed to it. The defaults (8
fetches, 8 waiting, 2 races, a window of 4, bounds of 20 s) are not yet
measured.

### Cores

`cached.cores` shards a node, from 1 to 64. Each core is a thread with its
own backend and its own share of everything above. A request is served by
the shard that owns its key; a client that does not route pays a relay
for each request that lands on another shard. On the DGX pair one core
served about 93,000 hits a second of 4 KiB from memory, 96% busy, with
16 requests in flight from one load thread
([`status.md`](status.md#measured)).

## Security

### Request verification

The cache is its own trust domain. SigV4 is an HMAC, so the cache can check
only signatures made with secrets it holds: it has its own key table, and
clients sign with keys from it, not with the origin's.

A request's SigV4 signature is recomputed over its head with the key's
secret and compared in constant time, the date within 15 minutes. An
unknown key is verified against a decoy secret, so it takes as long. No
body is hashed. Presigned URLs, `aws-chunked` bodies, SigV2 and SigV4a are
answered 501 `NotImplemented`. Any other failure, a bucket the cache does
not serve among them, is 403 `AccessDenied`, the same whether the object
is there or not.

The key file (`cached.keys_file`) has one key a line: its access key id,
its secret, and its grants, separated by spaces or tabs. Blank lines, and
lines whose first word starts with `#`, are skipped.

```text
# id                  secret                                    grants
AKIACACHEREADER00001  wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY  0:r: 1:r:tables/
AKIACACHEWRITER00001  je7MtGbClwBF/2Zp9Utk/h3yCo8nvbEXAMPLEKEY  0:rw:ingest/ 0:-:ingest/private/
```

A grant is `ORIGIN:RIGHTS:PREFIX`: the origin's number; `r`, `w`, `rw`, or
`-` for nothing; and the key prefix it covers, empty for the whole origin,
with `%XX` for any byte. For a key and an origin the grant with the
longest prefix of the object's key decides, so `-` takes back part of what
a shorter prefix gave; with no such grant nothing is allowed. A GET, a
HEAD and a listing need read (a listing, of the prefix it asks for); every
other call, a notice and a call sent on whole among them, needs write; a
copy needs read of its source too. A key or a grant given
twice, a word out of form, or more than the table holds refuses the whole
file.

The file is reread `keys.reread` (1 minute) after the last read. A reread
that fails or does not parse keeps the table as it was; one that parses
replaces it whole, so a key removed from the file is refused from the next
reread on, without a restart.

Without `cached.keys_file` the program trusts every request. Run it so
only on a network that is itself the trust boundary.

The cluster's own calls: `GET /?x-longshore-shards` tells a node's name,
its cores' ports and whether it is leaving, and needs no signature.
`GET /?x-longshore-membership` tells the whole map with each node's
address, and is signed like any other request.

### TLS

With `serve.tls = true` and a certificate chain and key in PEM
(`cached.tls_cert`, `cached.tls_key`), every client connection is TLS 1.3.
A cache planned for TLS that is given no certificate refuses to listen, so
it never serves in the clear by mistake. A build without the `tls` feature
refuses a TLS setting at start. The providers are the workspace's:
`aws-lc` (the default), `ring` and `rustls`.

TLS costs a copy: each body is sealed from its chunk into the connection's
TLS buffer. Measured on one cache core (16 requests in flight, all hits
from memory), TLS served 89,256 hits a second of 4 KiB against 94,271 in
the clear, 2.38 GB/s of 64 KiB hits against 3.68, and 3.20 GB/s of 1 MiB
hits against 5.53. The fast path is plain HTTP on a network that encrypts
below it: with IPsec packet offload on both cards, the cards doing the
encryption, 1 MiB hits ran at 5.44 GB/s against 5.53 in the clear, with
the cache core 31% busy against 25%. At small sizes the offload about
doubles each round trip (p50 164 to 336 µs at 4 KiB), so fewer hits come
back from the same number of requests in flight
([`cache-dgx-spark-pair-hits.md`](../../../bench/results/cache-dgx-spark-pair-hits.md)).

Between nodes of a cache that serves TLS there is no relay yet: such a
cache never sends a client's request on in the clear, and answers a
request for a key another node owns 503 at once. Relays between the cores
of one node go over Unix-domain sockets in the clear, since they never
leave the node. The longshore client routes to the owner itself and is
not affected.

### Credentials for origins

The cache reaches its origins with its own credentials, read from
`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and, for temporary keys,
`AWS_SESSION_TOKEN` when the program starts. One set serves every origin.
Clients never see them, and the origin sees the cache, not the client.

### What the cache trusts

- The origin's answers, after checking them: a block is entered only when
  the status, range, length and ETag are the ones asked, and the checksum
  matches where the origin sends one.
- The connection to the origin, for a block of a larger object. S3 gives a
  checksum only for a whole object or a whole part, so a ranged block has
  none. On a plain connection a bit that TCP's checksum missed would be
  cached; over TLS (`cached.origin.<n>.tls`, on unless set off) the
  record's tag catches it.
- Not its drives: every block read from disk is checked against its
  CRC-32C, and a log that does not check starts the tier cold.
- Not a client's network: every request is verified, unless the program
  is run without a key table.

## Running it

### Building

```sh
cargo build --release -p longshore_s3_cache --bin longshore-cached
```

The default build serves TLS with AWS-LC; `--no-default-features` builds no
TLS at all.

```text
longshore-cached /etc/longshore/cached.conf
```

The program takes one argument, its file. It prints how many shards serve
and how long they took to start, and, as each shard stops, what it did:
requests, reads, hits from memory and from disk, blocks fetched, calls
relayed to the origin and to other shards, blocks restored and saved.

### The file

One file holds the program's own lines, `cached.<name> = <value>`, and the
cache's settings, every other line. `#` starts a comment. Variables
`LONGSHORE_CACHE_<NAME>` override the cache's settings: the name in upper
case with dots as underscores (`LONGSHORE_CACHE_FILLS_IN_FLIGHT=16` sets
`fills.in_flight`). An unknown name, a value out of form or out of range,
a name given twice, a setting given while the one it needs is off, and
settings the plan would refuse together are each refused at start, naming
the line or the variable.

Bytes take `KiB`, `MiB`, `GiB` and `TiB`; durations a whole number of
`ms`, `s`, `m` or `h`, or `0` where none is allowed.

```text
cached.name = cache-0                 # the node, as the cluster knows it
cached.cores = 4                      # one shard a core
cached.pin = 0                        # core k's thread on CPU 0 + k
cached.listen = 0.0.0.0:9000          # the port the node's cores share
cached.port = 9100                    # core k's own port is 9100 + k
cached.unix_dir = /run/longshore      # each core's Unix-domain socket
cached.cluster_name = cache.cache.svc.cluster.local   # or cached.nodes = a:9000, b:9000
cached.keys_file = /etc/longshore/keys
cached.modes_file = /etc/longshore/modes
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

### The program's settings

| Name | Default | What it sets |
|---|---|---|
| `cached.name` | `node` | the node's name in the cluster's map |
| `cached.cores` | 1 | shards, 1 to 64 |
| `cached.pin` | `none` | the CPU core 0's thread is pinned to; core k's is that plus k (Linux) |
| `cached.listen` | `0.0.0.0:9000` | the port the node's cores share (`SO_REUSEPORT`) |
| `cached.port` | 9100 | core 0's own port; core k's is that plus k |
| `cached.bind` | `0.0.0.0` | the address each core's own port is bound at |
| `cached.unix_dir` | none | the directory of the cores' sockets, `longshore-<core>.sock`; without it, cores of one node relay over loopback TCP |
| `cached.portable` | false | `epoll` rather than `io_uring` on Linux |
| `cached.no_delay` | true | `TCP_NODELAY` on every connection a core accepts or opens to an origin |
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
| `cached.tls_cert`, `cached.tls_key` | none | PEM files the cache serves TLS with (`serve.tls = true`); given together |
| `cached.drives` | none | a directory on each drive of the disk tier, as many as `store.drives` |
| `cached.origin.<n>.bucket` | | the bucket, as clients name it and as the store knows it |
| `cached.origin.<n>.host` | | the store's host; `<bucket>.<host>` is asked unless `path_style`; an IP address is used as the address |
| `cached.origin.<n>.region` | | the region requests to it are signed for |
| `cached.origin.<n>.port` | 443, or 80 without TLS | its port |
| `cached.origin.<n>.tls` | true | ask it over TLS |
| `cached.origin.<n>.path_style` | false | the bucket in the path, not the host |
| `cached.origin.<n>.address` | resolved | its address, if it is not to be resolved |

Origins are numbered from 0, in order. `origins.count` is the number of
origins given, unless the settings say it themselves, when the two must
agree.

`cached.no_delay` is on because Nagle's algorithm holds a small segment
back until the one before it is acknowledged, and a client that delays its
acknowledgments (Linux does, by up to 40 ms) then waits that long for
every small answer. On 8 connections between two DGX Sparks, 4 KiB hits
from memory ran at about 125 a second with it off and 23,000 with it on.
Large bodies are not affected. Turn it off only where the number of
packets costs more than the latency of small answers.

### The cache's settings

The defaults are the library builders' own, but for the counts those take
as arguments. A duration's range is a millisecond to a day.

| Name | Default | Unit | Range | What it sets |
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

The same table, with each setting's source, is what
`longshore_s3_cache::settings::Settings::describe` writes, as a file that
reads back to the same settings.

### Cores and pinning

Each core is a thread with its own backend and its own `Cache`. With
`cached.pin = p`, core `k`'s thread is pinned to CPU `p + k`; pinning is
done on Linux only. On Linux the backend is `io_uring` unless
`cached.portable = true`; a container run under a seccomp profile that
refuses `io_uring` needs the profile in
[`deploy/seccomp/`](../../../deploy/seccomp/) or `cached.portable = true`.

A node of one core with no cluster listens on `cached.listen` only. Any
other node is sharded: each core listens on the shared port
(`cached.listen`, through `SO_REUSEPORT`), on its own port
(`cached.port + k`), and, with `cached.unix_dir`, on its Unix-domain socket.

A shard whose backend fails ends alone. The others serve on, and the keys
it owned are answered 503 at once while the node runs without it.

### The cluster and its membership

A key is owned by one shard: the node with the highest score of a hash of
(bucket, key) mixed with the node's name, then the core of it scored the
same way. Every node and the longshore client compute the same owner from
the same map. A node that leaves moves only its own keys, and a node's
cores split its keys evenly. Nothing is handed over between nodes: keys
that move are filled again from the origin.

Membership is `cached.nodes`, a list of shared ports, or
`cached.cluster_name`, a name whose A and AAAA records are the nodes. One
thread a node, the refresher, asks every node for its shards each
`cached.cluster_every`, a few at a time, and resolves the name on that
schedule whatever the records' lifetimes say. A node that does not answer
within `cached.cluster_round` is left out of the map until it does, so a
node that is starting serves nothing it does not own. A name that does not
resolve keeps the last map. Nodes of different sizes mix: each tells its
own cores.

A request for a key another shard owns is relayed to the owner, after it
was verified: to the owner's own port, or, for another core of the same
node, to its Unix-domain socket. The answer comes back through the shard
the client reached: one copy and one hop. A relayed request carries a mark
and is served where it arrives, so no request goes round while two nodes'
maps differ; one the arriving shard does not own by its map is read
without being kept. An owner that cannot be reached is answered 503
`ServiceUnavailable` at once.

### Clients that route

Any S3 client can use any shard; a client that knows the map avoids the
relay. The longshore client does this when built with
`Builder::cache(CacheSetup)`: the cache's nodes (a list, or a name and the
port they share), its bucket, its region, keys of the cache's key table, a
deadline (200 ms unless set) and how often the map is asked for (5 s
unless set).

- Reads (`fetch`, `stat`, `head`, `get`) and writes (`store`, `erase`,
  plain `put` without Object Lock headers, and a copy, through the owner of
  its destination) go to the owner. Multipart uploads, listings, `get_part`,
  `put` carrying Object Lock headers, and Object Lock operations
  (`get_object_lock_configuration`, `put_object_lock_configuration`,
  `get_object_retention`, `put_object_retention`, `get_object_legal_hold`,
  `put_object_legal_hold`, `erase_version`) go directly to the origin.
  Key-mutating Object Lock operations (`put` with Object Lock,
  `put_object_retention`, `put_object_legal_hold`, `erase_version`) enter
  the written table below so the owner is invalidated with a notice.
- An operation the shard could not take (no connection, a 503, nothing
  sent) goes to the origin at once. A read the shard has not answered by
  the deadline is cancelled and sent to the origin. A write sent and not
  answered is the caller's unknown outcome, and is not repeated at the
  origin.
- A key written at the origin directly is kept in a table of 256 an I/O
  thread, read from the origin while it is there, and told to its owner
  with a notice until the owner answers. A table that is full sends every
  read of that thread to the origin until a notice makes room.

### Starting, stopping, saving, restoring

At start each shard opens its disk tier and waits for it before it
listens. With `store.log` on, the log is taken back first: blocks of the
last run in the same boot, or of a planned stop in any boot, are on disk
and served from the first request.

A stop, on `SIGTERM` or `SIGINT`:

1. The node announces itself as leaving in what it tells the other nodes,
   which move its keys away at their next round.
2. It waits `cached.leave_wait`, serving meanwhile. In a cluster this is
   `cached.cluster_every + cached.cluster_round` unless set; set it above
   the DNS records' lifetime too when membership is a name.
3. Every shard stops: no new connection is taken, and every answer under
   way is sent. With `store.save`, the memory tier is written to the disk
   tier, the blocks most worth having back first, then the cache files,
   the log and their directories are synced and the log is marked.
   All of this is within `cached.stop_timeout`; a save cut off by the bound
   keeps what it wrote.

A second signal stops at once.

A log that ends in its mark is taken back after a reboot too. The start
that takes it back puts its own log in that one's place and syncs the
directory before any chunk is written again, so that the marked log is
gone for good. The saved blocks are disk blocks from the first request,
and are brought back to memory in the saved order by the store's own reads,
behind every request. Under `through` and `ttl` each kept path is confirmed
once before its first hit; under `immutable` it is served.

A kill, or a crash, loses the memory tier. The disk tier comes back at the
next start in the same boot, from the log; after a reboot it starts cold,
unless the last stop was planned and its mark written.

Give an orchestrator's grace period more than `cached.leave_wait` and
`cached.stop_timeout` together. The time a save takes is the memory tier
written at the drives' rate: the design estimates 64 GiB over four drives
at 3 GB/s each at about 6 s, over one about 22 s.

### Kubernetes

[`deploy/cache/`](../../../deploy/cache/) is an example: an image built from
the checkout, a headless service and a StatefulSet of pods of two cores
found by each other through the service's name, a volume per pod for the
disk tier, a RustFS origin, readers, and the scripts that scaled and rolled
it under load.

```sh
docker build -f deploy/cache/Dockerfile -t longshore-cached:dev .
kubectl apply -f deploy/cache/origin.yaml
kubectl apply -f deploy/cache/cache.yaml
kubectl scale statefulset cache --replicas=5
```

- **Membership is the service's name.** `cached.cluster_name` is the
  headless service; scaling the StatefulSet changes the cluster and
  nothing is reconfigured. A pod is in the records once it listens, which
  is once its disk tier is ready. The service does not publish pods that
  are not ready.
- **The pod's name is the node's name**, appended to the shared
  configuration as `cached.name` from `POD_NAME`.
- **A pod stopped leaves first.** `cached.leave_wait = 8s` is above the
  rounds (`cached.cluster_every = 2s`, `cached.cluster_round = 1s`) and the
  records' 5 s lifetime; `terminationGracePeriodSeconds: 40` is above the
  wait and `cached.stop_timeout = 20s` together.
- **A pod comes back warm.** Each pod's disk tier is on a volume of its own
  (`volumeClaimTemplates`), which outlasts the pod, with `store.log` and
  `store.save` on.
- The origin's credentials come from a secret as `AWS_ACCESS_KEY_ID` and
  `AWS_SECRET_ACCESS_KEY`.

On OrbStack's Kubernetes this example served 191,381 whole reads while
scaled 3, 5, 2 and 3 pods, and 159,246 over two rolling updates, with no
read failed; each pod stopped in 8.2 s (the leave, then a save of under
230 ms) and served again 35 to 70 ms after it started, with every saved
block back
([`cache-k8s-orbstack.md`](../../../bench/results/cache-k8s-orbstack.md)).

## The library

A program that runs the cache on its own loop plans and drives `Cache`
directly:

```text
CacheConfig::plan(limits, sizes)           once: the Limits with the cache's share added
config.origin_client(&limits, n)           once each: origin n's HTTP client, as planned
Cache::new(config, &limits, origins)       once: every table of the cache
    .with_keys(keys)                       verify requests with this key table
    .with_modes(modes)                     keep each prefix under its mode
    .with_tls(setup)?                      serve TLS, if planned with it
cache.open_disk(&mut io, &files)           once, with a disk tier
cache.listen(&mut io, addr)                once: listen and start accepting
io.tick(wait, &mut out)                    collect
cache.on_completion(&mut io, c)            route: false means "not mine"
cache.poll(&mut io, io.now_ns())           drive everything once a turn
cache.next_event()                         pull events until None
```

`longshore_s3_cache::settings` turns a settings file and the environment
into the sizes the plan takes. `Cache` is neither `Send` nor `Sync`: it
stays on the thread that drives it. The crate's module documentation
describes each part; `src/bin/longshore-cached/` is a complete program.
