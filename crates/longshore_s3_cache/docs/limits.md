# Limits of the S3 cache

What `longshore_s3_cache` and `longshore-cached` cannot hold, what they
refuse, and what they do not do. How the cache works is in
[`cache.md`](cache.md); what is built and measured is in
[`status.md`](status.md).

## Sizes

| What | Limit | What happens past it |
|---|---|---|
| A block (`store.block`) | a power of two from 64 KiB to 16 MiB, and a multiple of the backend's block for direct I/O; fixed at build | the plan is refused at start |
| Blocks of one object | 2^24 (16,777,216): 16 TiB at 1 MiB blocks, 256 TiB at 16 MiB | the object is not kept |
| An object key (`store.key_max`) | 1 KiB at most, 1 KiB unless set | a request whose decoded key is longer is answered 400 |
| An ETag | 96 bytes | an object with a longer ETag, or none, is not kept |
| An object's describing headers (`store.headers_max`) | 60 KiB at most; 4 KiB unless set, or less if an answer buffer holds less | the object's reads are relayed uncached, with all of its headers |
| A request head | one small buffer of the connection: 16 KiB in the program, never more than 65,535 bytes | answered 400 `BadRequest` and the connection closed |
| A PUT body kept | one block | a longer body is relayed as it arrives and not kept |
| A multipart upload kept | every part but the last exactly one block; at most `uploads.parts` parts (10,000 at most), `uploads.count` uploads at once | the upload is relayed and not kept |
| A listing's document | one block | answered 503 |
| A relayed request's headers | 64 headers in 8 KiB | answered 400 before anything is sent |
| An access key id, a secret | 128 bytes each at most (`keys.id_max`, `keys.secret_max`) | the key file is refused; at a reread the table is kept |
| A grant's prefix | 1 KiB unless set (`keys.prefix_max`) | the key file is refused; at a reread the table is kept |

## Counts

| What | Limit |
|---|---|
| Cores of a node (`cached.cores`) | 1 to 64 |
| Nodes of a cluster | 64, each of up to 64 cores |
| A node's name (`cached.name`) | 63 bytes |
| Origins (`origins.count`) | 65,535 |
| Pieces of one answer on their way (`serve.window`) | 1 to 16 |
| Chunks of a body relayed as it arrives (`serve.stream_chunks`) | 2 to 16 |
| Times a read starts over before it is answered 503 | 4 |
| Second fetches of one block | 1 |
| Nameservers used | 2, the first two of `/etc/resolv.conf` unless `cached.nameservers` is set |
| Keys a longshore client wrote at the origin and has not yet told the owner | 256 an I/O thread; a full table sends every read of that thread to the origin |

Every other table (connections, paths, chunks, fetches, waiters, keys,
grants, rules) has the size its setting gives, made when the cache is
built. Nothing grows after that. What does not fit is refused, waits for
room within a bound, or is relayed uncached, as said below.

## What is refused

Errors the cache makes itself are in S3's XML form.

| Status | When |
|---|---|
| 400 `BadRequest` | a request that cannot be read: a bad target, key or argument, a key longer than `store.key_max`; a head that does not parse or is too large, which also closes the connection |
| 400 | a header of a relayed call that cannot be carried, before anything is sent |
| 403 `AccessDenied` | a signature that does not verify, a key or grant that does not allow the call, a bucket the cache does not serve; the same answer whether the object is there or not |
| 411 `MissingContentLength` | a write whose body's length is not declared |
| 501 `NotImplemented` | a presigned URL, an `aws-chunked` body, SigV2 or SigV4a; a copy whose source is in another bucket than its destination; a body on a call that takes none |
| 503 `SlowDown`, with `Retry-After` | no room: the fetches and their waiting room are full, the origin has no room for another relayed call, or no memory chunk came free within `serve.answer_timeout`; the connection is kept |
| 503 `ServiceUnavailable`, with `Retry-After` | the owner of a key cannot be reached, its address is not known, or it is another node of a cache that serves TLS; the origin gave no answer |

A request with a body the cache will not read is answered and its
connection closed. A failure after an answer's head went out closes the
connection.

## Bounds in time

- A request head must arrive whole within `serve.head_timeout` (20 s), and
  an answer must make progress within `serve.answer_timeout` (20 s); past
  either the connection is closed.
- A kept multipart upload with no part and no end within
  `uploads.timeout` (1 minute) is released.
- A planned stop ends within `cached.stop_timeout` (20 s); a save cut off
  by it keeps what it wrote.
- A signature's date must be within 15 minutes of the cache's clock.

## What it does not do

### Storage

- **Durability.** The disk tier promises warmth, not durability. A kill
  loses the memory tier. The log is not synced while the cache runs, so
  after a reboot the disk tier starts cold, unless the last stop was
  planned and wrote its mark.
- **Packing.** An object smaller than a block takes a whole chunk.
- **A drive that fails every write** costs a write for each victim and
  loses no data, but is not given up on its own.
- **A format it does not know.** A log of a format this build does not
  write is not read, and the tier starts cold.

### Fetching

- **Sending a block before it is whole.** A fetch is one GET a block into
  one chunk, and a miss is answered when its first block is whole. Larger
  GETs spanning several blocks are Later.
- **A checksum for a block of a larger object.** S3 gives a checksum only
  for a whole object or part. Such a block rests on the connection to the
  origin: over TLS its records are authenticated, in the clear only TCP's
  checksum covers it.
- **Hashing bodies.** No body is run through a cryptographic hash, on
  verification or anywhere else.
- **Reads without a key under no mode.** The uncached relay of a key under
  no rule fetches one block at a time.

### Serving

- **HTTP/2, ALPN, and Google Cloud Storage as an origin.**
- **Presigned URLs and `aws-chunked` bodies** (501).
- **Relays between nodes of a cache that serves TLS.** Such a cache answers
  a request for a key another node owns 503 at once. How such relays are
  protected is an open question in the design.
- **Noticing a client that hung up while its request waits on a fetch**
  before the next send to it, a bound or a stop.
- **Keeping a body longer than a block, or the parts of an upload whose
  parts are not whole blocks.** They are relayed and not kept.
- **Keeping a write under a customer's key (SSE-C).**
- **Repeating a relayed call.** It is sent to the origin once; its client
  decides whether to try again.

### Consistency

- **Seeing writes around the cache under `immutable` and `through`.** An
  object rewritten or deleted around the cache is served as it was until a
  fetch of a block the cache does not hold is refused by the origin (see
  [`cache.md`](cache.md#what-each-mode-cannot-see)).
- **Invalidation from the origin's event notifications.** Later.
- **Rereading the mode file.** The program reads it once, at start.
- **Exact `ttl` for paths learned from a write or a listing.** Their period
  counts from the answer, not from when the request was sent.
- **Stopping a read that comes while a PUT's body is still arriving.** It
  is served from the cache; the write counts as in flight from its relay
  on.

### Cluster

- **Handing over cached bytes.** Keys that move to another owner are filled
  again from the origin.
- **Replicas of hot keys.** Each key has one owner. Later.
- **The Kubernetes API.** Membership is a DNS name or a list; nothing else
  is asked.

### The program

- **Rereading the origins' credentials.** They are read from the
  environment at start; one set serves every origin.
- **Reporting counts while it runs.** Each shard prints what it counted
  when it stops.
- **Pinning off Linux.** `cached.pin` is applied on Linux only.
