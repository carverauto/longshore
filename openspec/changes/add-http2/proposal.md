# Change: An HTTP/2 client, longshore_h2

## Why
Issue #89 asks for a gRPC client so longshore can reach Google Cloud
Storage's gRPC API (`google.storage.v2`). Zonal buckets take large and
appended writes only through gRPC's `BidiWriteObject`
(`update-gcs-xml-coverage`, *Risks*). gRPC runs only over HTTP/2.

`openspec/project.md` lists HTTP/2 as not planned, because S3 gains
nothing from it over pooled HTTP/1.1 connections. That reasoning still
holds for S3 and for Google Cloud Storage's XML API. It does not hold for
gRPC. This change reverses the decision for that one use: HTTP/2 becomes
the transport gRPC runs on, and the S3 and XML paths stay on HTTP/1.1.

The available Rust HTTP/2 stacks (`h2`, `hyper`, and `tonic` on top of
them) need `tokio`, allocate for each frame and header map, and do their
own I/O. That breaks first principles 1, 2 and 5. So HTTP/2 is written
in-tree, without I/O, against `Io`, as the HTTP/1.1 client already is.

The work is too large for one change, so it is split. This change builds
HTTP/2 alone, and checks it against real servers before anything is built
on it. Two later changes follow:

1. `add-grpc`: gRPC framing, the protobuf wire codec, calls, and a
   shareable client with its loom model checks
2. `add-gcs-grpc`: Google Cloud Storage over gRPC

## What Changes
- **TLS: ALPN and scatter open.** Client setups can offer application
  protocols, and the protocol the server selects is reported once the
  handshake completes. An HTTP/2 connection over TLS is refused if the
  server does not select `h2`. Server setups can select from the
  protocols a client offers, so the in-tree test server can speak HTTP/2.
  `longshore_tls` also gains scatter open for records that straddle
  destinations at frame boundaries (frame headers, `PADDED` DATA
  `Pad Length` bytes and HTTP/2 padding to the connection buffer, DATA
  bytes to the owning stream's ring, with the TLS 1.3 inner content-type
  byte and TLS padding landing as scratch within writable free space):
  on `aws-lc` via AWS-LC's streaming GCM EVP cipher interface with no
  post-decryption copy (parsing any in-record frame header and `PADDED`
  DATA `Pad Length` provisionally solely to pick destinations within
  writable free space, falling back to the connection buffer on parse
  failure or lack of room, with all protocol action waiting until the
  tag verifies),
  and on `ring` and `rustls` by opening in place in the TLS staging
  buffer and copying parts out to their destinations (on `ring` and
  `rustls`, every received TLS byte is copied once).
- **New crate `longshore_h2`**, `publish = false` and not re-exported by
  the `longshore` facade until `add-grpc` ships on it:
  - **A client connection without I/O** (RFC 9113) over a
    `longshore_stream::Stream`, either over TLS with ALPN `h2` or in
    cleartext with prior knowledge. It handles the preface, SETTINGS in
    both directions, every frame type, CONTINUATION, padding, PING,
    GOAWAY and RST_STREAM. Each RFC rule that can fail a connection or a
    stream does so with the error code the RFC names.
  - **HPACK** (RFC 7541): fixed-size dynamic tables on both sides,
    allocated at build. The encoder indexes the fields that repeat on
    every request of a connection, so a bearer token crosses the wire
    once per connection. Huffman encoding, and Huffman decoding from a
    constant table without allocation.
  - **Streams in fixed slots**, planned at build (`H2Config::plan`):
    connections per endpoint, streams per connection, a fixed ring of
    recently locally-reset stream ids (`reset_ids_max`), header-block
    and head sizes, the largest message a caller holds lent whole,
    per-stream receive areas, and windows. They are bounded by the
    peer's `SETTINGS_MAX_CONCURRENT_STREAMS` as well. Requests and
    responses carry headers, a body and trailers, and either side can
    stream for as long as the stream lives.
  - **Directed lending receive and gathered send.** Each stream has its
    own receive ring sized to its window, and frame headers, header
    blocks, control frames and HTTP/2 DATA padding land in a
    per-connection receive buffer holding at least a full TLS record's
    plaintext. After a DATA frame header (and, if `PADDED`, its
    `Pad Length` byte) is parsed, its data bytes land straight in that
    stream's ring (by a sized receive on plain TCP, split into two parts
    when wrapping, or by TLS scatter open), and are lent to the caller
    as ranges of that ring. A stream's ring is reclaimed only from its
    oldest lent byte, flow-control windows are credited by reclaimed (or
    discarded) bytes rather than out-of-order give-backs, and the
    connection window is sized for every stream's window, so a slow
    reader or one holding an old segment fills only its own ring and
    stalls only its own stream. Bodies are sent from the caller's
    registered buffers, with frame headers gathered around them.
  - **Lifetimes on the client's clock**: SETTINGS acknowledgement,
    keepalive PING and its timeout, idle and age limits, and stream
    deadlines. A GOAWAY drains its connection. Streams the server never
    processed are reported as such, so a caller can tell which ones are
    safe to send again.
  - **Bounds against a hostile server**, each counted and named, with
    rate limits measured per interval on the client's clock: floods of
    CONTINUATION, PING, SETTINGS, RST_STREAM, empty DATA frames, and
    every other received frame except the exact exemptions (`DATA` on a
    non-closed stream with at least `data_frame_small` data bytes,
    credit-restoring `WINDOW_UPDATE`s for uncredited sent bytes on
    stream 0, on any stream holding its slot, or on a locally-reset
    stream while in the fixed `reset_ids_max` ring, ACKs matching the
    client's own outstanding `PING` or `SETTINGS`, and an active
    stream's final response head and trailers),
    capped at `small_frames_max` per interval, plus oversized header
    lists, window overflow, and table-size changes outside what was
    advertised.
  - **Statecharts**: a connection's life and a stream's states are
    declared with `statechart!`.
  - **A test server** behind `sim`: an HTTP/2 server connection driven
    over `Io`, scriptable with faults. Later changes build fake gRPC
    services on it.
- **Checks**:
  - Hegel property tests: HPACK and Huffman round trips, a decoder that
    takes any bytes within its bounds, frame round trips, flow-control
    accounting, and stream states against the RFC's table
  - HPACK conformance against RFC 7541 Appendix C and a vendored corpus
  - Fuzz targets for frames, HPACK and the connection
  - Simulation tests with network faults and a misbehaving server
  - A stateright exploration of the connection, with deliberate bugs it
    must find
  - `cargo-mutants` over the crate
  - The allocation guard on the steady state
  - A real-kernel self-check (`h2_uring`) on `io_uring` and `epoll`
  - A differential test against the `h2` crate's server, in
    `longshore-bench` only
- **Measured and run for real**:
  - A feasibility-gate spike before building the connection confirming
    streaming GCM through `aws-lc-sys`, measuring TLS scatter open
    (including splits at in-record frame headers) against AEAD open for
    each provider, and measuring sized receives per frame on plain TCP
    (`io_uring` and `epoll`) for frames of 1 byte up to 16 KiB, compared
    against `h2`
  - Criterion benchmarks of HPACK, framing and per-stream cost
  - CPU per GiB and throughput against `h2`, in `longshore-bench`
  - GETs over HTTP/2 from `storage.googleapis.com`, Google's own front
    end and the server the gRPC client will talk to
  - Hand-framed gRPC calls to Google Cloud Storage's gRPC endpoint: a
    unary `GetObject`, and a `ReadObject` of a large object read slowly.
    These show that trailers, long-lived streams and the server's flow
    control work before `add-grpc` relies on them
  - Results recorded in `bench/results/`
- **Not in this change** (reasons in `design.md`):
  - gRPC, protobuf and Google Cloud Storage over gRPC, which the two
    follow-on changes cover
  - an HTTP/2 server for users
  - HTTP/2 for S3 or the XML API
  - server push
  - PRIORITY frames and RFC 9218 priorities
  - the HTTP/1.1 `Upgrade` to h2c
  - extended CONNECT
  - HTTP/3
  - loom model checks, because `longshore_h2` has no state shared
    between threads; the first is the shareable client in `add-grpc`

## Impact
- Affected specs: `http2-client` (ADDED), `tls-providers` (ADDED: ALPN,
  scatter open), `model-checking` (ADDED: the HTTP/2 connection explored)
- Affected code: new `crates/longshore_h2`; `longshore_tls` (ALPN in
  `ClientSetup` and `ServerSetup`, the protocol selected exposed by the
  handshake, and scatter open of a record into split destinations);
  `longshore_stream` (the selected protocol and scatter-open receive
  passed through);
  the workspace `Cargo.toml`; `fuzz/`; `crates/longshore-bench`;
  `scripts/test-explore.sh`, `scripts/test-mutants.sh`,
  `scripts/test-linux.sh`; `docs/h2.md`; `openspec/project.md` (the
  crate list, and HTTP/2 moved out of *Not planned*)
- Depends on: `add-statechart` (archived) for `statechart!`
- Part of #89, which stays open until `add-gcs-grpc` lands
- First principles: all seven hold fully on plain TCP and on the default
  `aws-lc` TLS provider; on `ring` and `rustls`, every received TLS byte
  is copied once (the existing open copies ciphertext into the
  destination before opening in place, and straddling records are opened
  in place in the TLS staging buffer and copied out to their
  destinations — a provider exception alongside `rustls`'s existing
  per-record allocation). `design.md` says how each principle holds and
  states the fallback if the task 2.4 feasibility gate fails. The one
  new dependency, `h2`, is confined to `longshore-bench` as a comparison
  and is not on the data path.
