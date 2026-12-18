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
- **TLS** (`longshore_tls`, `longshore_stream`):
  - **ALPN.** Client setups can offer application protocols, and the
    protocol the server selects is reported once the handshake
    completes. Server setups can select from the protocols a client
    offers, so the in-tree test server can speak HTTP/2. Every provider.
  - **Opening a record in parts.** A pull-driven record opener on
    `aws-lc` decrypts a record into destinations its caller chooses one
    chunk at a time, through AWS-LC's streaming GCM, and verifies the tag
    at the end. It knows nothing of HTTP/2. HTTP/2 uses it to put each
    stream's data straight into that stream's ring, because one record
    can carry frames of several streams.
  - **Sealing a record from parts.** One record sealed from several
    slices (frame headers from the send area, payload from the caller's
    buffer), with no copy.
  - **Cipher contexts allocated at setup**, so keying, suite changes
    and clearing allocate nothing in AWS-LC.
- **New crate `longshore_h2`**, `publish = false` and not re-exported by
  the `longshore` facade until `add-grpc` ships on it:
  - **A client connection without I/O** (RFC 9113) over a
    `longshore_stream::Stream`, over TLS with ALPN `h2` on the `aws-lc`
    provider, or in cleartext with prior knowledge on any build. It
    handles the preface, SETTINGS in both directions, every frame type,
    CONTINUATION, padding, PING, GOAWAY and RST_STREAM. Each RFC rule
    that can fail a connection or a stream does so with the error code
    the RFC names.
  - **HPACK** (RFC 7541): fixed-size dynamic tables on both sides,
    allocated at build. The encoder indexes the fields that repeat on
    every request of a connection, so a bearer token crosses the wire
    once per connection. Huffman encoding, and Huffman decoding from a
    constant table without allocation.
  - **Streams in fixed slots**, planned at build (`H2Config::plan`), with
    plans that break the sizing invariants or the RFC's limits refused.
    Requests and responses carry headers, a body and trailers, and
    either side can stream for as long as the stream lives.
  - **Directed lending receive and gathered send.** Each stream has its
    own receive ring sized to its window. A DATA frame's data bytes land
    straight in it, with no copy, and are lent to the caller as ranges
    of that ring and given back in order. A slow reader fills only its
    own ring and stalls only its own stream. Bodies are sent from the
    caller's registered buffers.
  - **Closed streams handled as RFC 9113 §5.1 asks**: an error for data
    on a stream the server ended, in-flight frames tolerated on streams
    the client reset (with HPACK kept in step), and a planned ring of
    recently reset ids.
  - **Lifetimes on the client's clock**: SETTINGS acknowledgement,
    keepalive PING and its timeout with a capped backoff, idle and age
    limits, stream deadlines, and retirement before the TLS record
    limit. A GOAWAY drains its connection. Streams the server never
    processed are reported as such, so a caller can tell which ones are
    safe to send again.
  - **Bounds against a hostile server**, each counted and named, with
    rate limits measured per interval on the client's clock:
    CONTINUATION, PING, SETTINGS, RST_STREAM and empty-DATA floods; a
    count of every frame that neither answers the client nor carries
    real data, and over TLS of short records beyond one per frame, each
    with an allowance that grows with the bytes received, so the work
    per byte stays bounded at any link speed; oversized header
    lists, window overflow, and table-size changes outside what was
    advertised.
  - **Statecharts**: a connection's life and a stream's states are
    declared with `statechart!`.
  - **A test server**, `longshore_h2::server`, an ordinary module as
    HTTP/1.1's is: an HTTP/2 server connection driven over `Io`,
    scriptable with faults. Later changes build fake gRPC
    services on it.
- **`Io`**: a `stream_rings` buffer class in `Limits`, so HTTP/2's
  stream rings do not set the size of every large buffer on a shared
  ring; and a vectored receive, `Op::RecvSpans`, if the feasibility gate
  shows it is needed to keep plain-TCP receives at one per frame.
- **Checks**:
  - Hegel property tests: HPACK and Huffman round trips, a decoder that
    takes any bytes within its bounds, frame round trips, flow-control
    accounting, the small-frame and short-record counts, stream states
    against the RFC's table, and record opens in parts against whole
    opens
  - HPACK conformance against RFC 7541 Appendix C and a vendored corpus
  - Fuzz targets for frames, HPACK and the connection
  - Simulation tests with network faults and a misbehaving server
  - An exploration of the connection on `ultrastate_sweep`, with deliberate bugs it
    must find
  - `cargo-mutants` over the crate
  - The allocation guard on the steady state, with AWS-LC's allocator
    hooked to it
  - A real-kernel self-check (`h2_uring`) on `io_uring` and `epoll`
  - A differential test against the `h2` crate's server, in
    `longshore-bench` only
- **Measured and run for real** (first measurements, from a probe
  client on 2026-12-09, are in `design.md`, *Evidence from real
  servers*; they shaped the whole-frame credits and the small-frame
  allowance):
  - A feasibility gate before the connection is built: AWS-LC
    streaming GCM against a stated bar (no allocation, within 10% of
    the existing open), whose failure stops the change for a decision;
    and plain-TCP receives per frame, which decides on `Op::RecvSpans`
  - Criterion benchmarks of HPACK, framing and per-stream cost
  - CPU per GiB and throughput against `h2`, in `longshore-bench`
  - GETs over HTTP/2 from `storage.googleapis.com`, Google's own front
    end and the server the gRPC client will talk to
  - Hand-framed gRPC calls to Google Cloud Storage's gRPC endpoint: a
    unary `GetObject`, and a `ReadObject` of a large object read slowly.
    These show that trailers, long-lived streams and the server's flow
    control work before `add-grpc` relies on them
  - Whether Google's front end sends a TLS KeyUpdate on long transfers
    (#91)
  - Results recorded in `bench/results/`
- **Not in this change** (reasons in `design.md`):
  - gRPC, protobuf and Google Cloud Storage over gRPC, which the two
    follow-on changes cover
  - HTTP/2 over TLS with `ring` or `rustls`
  - TLS 1.3 KeyUpdate (#91)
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
  cipher contexts allocated at setup, opening a record in parts, sealing
  a record from parts), `model-checking` (ADDED: the HTTP/2 connection
  explored)
- Affected code: new `crates/longshore_h2`; `longshore_tls` (ALPN in
  `ClientSetup` and `ServerSetup` and the protocol selected; on
  `aws-lc`, the cipher contexts, the record opener and gathered
  sealing); `longshore_stream` (the selected protocol, the opener and a
  gathered send passed through); `longshore_common` (the `stream_rings`
  class in `Limits`, and `Op::RecvSpans` on the three backends, if
  adopted); the workspace `Cargo.toml`; `fuzz/`;
  `crates/longshore-bench`; `scripts/test-explore.sh`,
  `scripts/test-mutants.sh`, `scripts/test-linux.sh`; `docs/h2.md`;
  `openspec/project.md` (the crate list, `Limits`'s `stream_rings`
  class, and HTTP/2 moved out of *Not planned*)
- Depends on: `add-statechart` (archived) for `statechart!`
- Part of #89, which stays open until `add-gcs-grpc` lands
- First principles: all seven hold, with no exception, in every
  configuration `longshore_h2` supports (cleartext on any build, TLS on
  `aws-lc`). HTTP/2 over TLS is not offered on `ring` or `rustls`,
  because neither can open a record into several destinations without a
  copy; `design.md` gives the reasoning and the alternative of amending
  the principles. The one new dependency, `h2`, is confined to
  `longshore-bench` as a comparison and is not on the data path.
