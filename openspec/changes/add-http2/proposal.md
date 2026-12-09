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
  `longshore_tls` also gains scatter open so a received TLS record can
  be opened straight into split destinations at frame boundaries (frame
  headers to the connection buffer, DATA payloads to the owning stream's
  area).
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
    connections per endpoint, streams per connection, header-block and
    head sizes, the largest message a caller holds lent whole, per-stream
    receive areas, and windows. They are bounded by the peer's
    `SETTINGS_MAX_CONCURRENT_STREAMS` as well. Requests and responses
    carry headers, a body and trailers, and either side can stream for
    as long as the stream lives.
  - **Directed lending receive and gathered send.** Each stream has its
    own contiguous receive area sized to its window, and frame headers,
    header blocks and control frames land in a small per-connection
    buffer. After a DATA frame header is parsed, its payload lands
    straight in that stream's area (by a sized receive on plain TCP, or
    by TLS scatter open), and is lent to the caller as ranges of that
    area. Giving segments back frees that space and returns flow-control
    window, and the connection window is sized for every stream's
    window, so a slow reader fills only its own area and slows only its
    own stream. Bodies are sent from the caller's registered buffers,
    with frame headers gathered around them.
  - **Lifetimes on the client's clock**: SETTINGS acknowledgement,
    keepalive PING and its timeout, idle and age limits, and stream
    deadlines. A GOAWAY drains its connection. Streams the server never
    processed are reported as such, so a caller can tell which ones are
    safe to send again.
  - **Bounds against a hostile server**, each counted and named: floods
    of CONTINUATION, PING, SETTINGS, RST_STREAM and empty DATA frames,
    oversized header lists, window overflow, and table-size changes
    outside what was advertised.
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
  - A spike before building the connection measuring directed receive
    per DATA frame on plain TCP (`io_uring` and `epoll`) and TLS scatter
    open across providers, against `h2`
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
- First principles: all seven hold, and `design.md` says how for each.
  The one new dependency, `h2`, is confined to `longshore-bench` as a
  comparison and is not on the data path.
