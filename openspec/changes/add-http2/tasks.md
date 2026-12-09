Each group ends with a review of its own diff. Its findings are fixed
before the next group starts. Work happens in a treehouse worktree on
`/Volumes/Build`, and every pull request goes through the no-mistakes gate.

## 1. Codecs
- [ ] 1.1 `crates/longshore_h2`: Apache headers, workspace lints, `publish = false`, not in the facade; `tls` and the provider features as `longshore_http_client` has them; the `sim` feature; `openspec/project.md`'s crate list
- [ ] 1.2 Frames: a reader of one frame header and payload bounds from borrowed bytes; writers for every frame type into the send area; padding; every size and flag rule of RFC 9113 §6, each failing with the code the RFC names
- [ ] 1.3 HPACK: the integer and string codecs; Huffman encoding, and decoding from a constant table; the dynamic table as fixed rings; a streaming decoder with bounded memory; an encoder with `Repeat` and `Sensitive` fields and size updates
- [ ] 1.4 Conformance: RFC 7541 Appendix C; `hpack-test-case` if its licence allows vendoring it, with the licence recorded, otherwise noted in `design.md`
- [ ] 1.5 Hegel properties: HPACK round trips with evictions and size updates and the tables equal after every block; a decoder that takes any bytes within its bound; Huffman, integer and frame round trips
- [ ] 1.6 Fuzz targets `h2_frames` and `hpack_decode`
- [ ] 1.7 Criterion: HPACK encoding of a gRPC-shaped head, cold and warm; decoding a head and trailers; Huffman decoding; parsing and emitting a 16 KiB DATA frame
- [ ] 1.8 Review of group 1

## 2. TLS: ALPN, scatter open and feasibility gate
- [ ] 2.1 `ClientSetup::with_alpn` and `ServerSetup::with_alpn` (and the `_using` forms where they exist); the selected protocol reported by the handshake and passed through `Stream`
- [ ] 2.2 Scatter open in `longshore_tls` across `aws-lc`, `ring` and `rustls`, exposed through `longshore_stream::Stream`: existing AEAD open only once the current frame's header and (when `PADDED`) its `Pad Length` byte have already been consumed (so the next plaintext byte is a data byte) and the remaining data bytes (excluding HTTP/2 padding) cover the record (assuming no TLS padding) and fit in one destination, otherwise scatter open (including when a record begins at a frame header or a `PADDED` DATA frame's `Pad Length` byte); on `aws-lc`, progressive streaming GCM via `EVP_aes_128_gcm` / `EVP_aes_256_gcm` (`EVP_DecryptUpdate` per destination within writable free space assuming no TLS padding, provisional parsing of any in-record frame header and `PADDED` DATA `Pad Length` byte solely to choose destinations within writable free space — directing only `frame length - 1 - Pad Length` data bytes to the stream's ring and trailing HTTP/2 padding, parse failures, or closed/no-room streams to the connection buffer — `EVP_DecryptFinal` verifying the tag before any protocol action, failed tag discarding every write and ending the connection, inner content-type byte and TLS padding landing as scratch within writable free space and stripped after verification); on `ring` and `rustls`, in-place open in the TLS staging buffer copying parts out to their destinations (every received TLS byte is copied once on these providers); no allocation after keys are set
- [ ] 2.3 Tests: ALPN (`h2` selected; no protocol selected; the HTTP/1.1 client unchanged when it offers nothing) and scatter open (single-destination AEAD path; straddling destinations with an embedded in-record frame header, including parse-failure and no-room fallback to the connection buffer; `PADDED` HTTP/2 DATA frame over TLS — embedded in a record, a record beginning right at the `Pad Length` byte after the 9-byte header ended the previous record, and spanning records — confirming scatter open is used and `Pad Length` and trailing HTTP/2 padding land in the connection buffer and never enter the stream's ring; padded TLS record whose content is the middle of a DATA frame's data bytes with scratch staying within writable free space and bytes past real content not lent or counted; record with an embedded frame header and a tampered tag discarding every write with no protocol action and never touching lent bytes; `alloc_guard`), across each provider feature
- [ ] 2.4 Feasibility gate spike before group 3: confirm streaming GCM (`EVP_aes_128_gcm` / `EVP_aes_256_gcm`) is reachable through `aws-lc-sys`, measure its cost against the existing AEAD open at real record sizes and split points (including splits at in-record frame headers) for each provider (`aws-lc`, `ring`, `rustls`), and measure the sized receives per frame on plain TCP (`io_uring` and `epoll`), with frames of 1 byte up to 16 KiB, against the `h2` crate, with results recorded in `bench/results/`; if the gate fails, adopt `design.md`'s fallback (bounded copy of straddling bytes on every provider)
- [ ] 2.5 Review of group 2

## 3. The connection
- [ ] 3.1 `H2Config` and `H2Config::plan`: every size of `design.md` (including `message_max`, per-stream receive rings sized to `stream_window`, the per-connection receive buffer holding at least a full record's plaintext, and the TLS staging buffer), the window-sizing invariants (`connection_window >= streams_max × stream_window`, `stream_window >= message_max`, and `stream_window >= 65,535`) checked, typed refusals naming the setting
- [ ] 3.2 The connection's and the stream's statecharts with `statechart!`
- [ ] 3.3 Preface and SETTINGS in both directions; acknowledgement and its timeout; the server's settings applied, a mid-stream `INITIAL_WINDOW_SIZE` change included
- [ ] 3.4 Streams in fixed slots: `open`, `send`, `send_trailers`, `reset`; head validation in both directions; 1xx heads; trailers; `content-length` (exempting responses to `HEAD`, `204` and `304` with no content); closed and idle stream ids
- [ ] 3.5 Receive: per-connection receive buffer (holding at least a full record's plaintext) for frame headers, header blocks, control frames, and HTTP/2 DATA `Pad Length` and trailing padding; per-stream receive rings reclaimed only from the oldest lent byte; directed receive of only DATA frame data bytes (`frame length - 1 - Pad Length` when `PADDED`) into each stream's ring (on plain TCP, sized receive only once the frame header and any `PADDED` 1-byte `Pad Length` have been consumed via a separate receive into the connection buffer, split into two parts when wrapping, with trailing HTTP/2 padding received into the connection buffer and discarded; over TLS, AEAD open only once the header and any `Pad Length` byte have been consumed so the next plaintext byte is a data byte and remaining data bytes excluding HTTP/2 padding cover the record and fit in one destination, otherwise TLS scatter open — including a record beginning at a frame header or `Pad Length` byte, straddling, wrapping, or padded records — with provisional in-record frame-header and `Pad Length` routing within writable free space, all protocol action after tag verification, and TLS padding stripped after verification); lending ranges, out-of-order `give_back`, slot held until all lent segments are given back; stream and connection windows credited by reclaimed or discarded bytes (including HTTP/2 DATA `Pad Length` and padding) as `design.md` says; tests for a `PADDED` DATA frame over plain TCP and over TLS (including a TLS record beginning at the `Pad Length` byte)
- [ ] 3.6 Send: the send area, batches in the order control, HEADERS, DATA in turn; payloads sent from the caller's registered buffers, and over TLS sealed from them
- [ ] 3.7 Time: PING keepalive and timeout; stream deadlines; age and request limits; GOAWAY received (draining, `NotProcessed`, lower last ids) and sent; `REFUSED_STREAM`; `too_many_pings` backoff; stream ids exhausted
- [ ] 3.8 The bounds table, the small-frame bound (`data_frame_small`, `small_frames_max`, counting frames of any type with payload shorter than `data_frame_small` per tick alongside the existing PING, SETTINGS, RST_STREAM and empty-DATA limits) included: every limit a setting with a default, counted in diagnostics, and its breach ending the connection with the code shown
- [ ] 3.9 Endpoints and connections per endpoint: a stream opens on a connection with a free slot under the server's `MAX_CONCURRENT_STREAMS`, or a new connection is made, or `open` is refused with a reason
- [ ] 3.10 Hegel properties: flow-control and stream-ring accounting (including out-of-order give-back, oldest-byte reclamation and wrap-around); stream states against RFC 9113 §5.1
- [ ] 3.11 Review of group 3

## 4. Test server and checks on the simulator
- [ ] 4.1 The test server behind `sim`: a server connection over `Io`, plain and TLS with ALPN, scriptable responses, trailers and streaming both ways, and a misbehaving mode for every row of the bounds table and every protocol error
- [ ] 4.2 Simulation tests on `SimIo` with seeded network faults and deterministic trace hashes: unary-shaped and long-lived streams; many streams on one connection; window starvation; a slow consumer or one holding an old segment while giving back newer ones (fills only its own ring, with PING and other streams continuing); GOAWAY at every point of a stream; keepalive timeout; TLS and cleartext
- [ ] 4.3 Fuzz target `h2_connection`: a client fed arbitrary server bytes after a valid preface, ending in events or a connection error, within its bounds
- [ ] 4.4 The exploration (`model-checking`, *HTTP/2 connection explored*) in `scripts/test-explore.sh`, with its deliberate bugs under `--cfg longshore_mutant`, each found; coverage of the stream statechart
- [ ] 4.5 `alloc_guard`: the steady state with the heap sealed
- [ ] 4.6 `cargo-mutants` over `longshore_h2` in `scripts/test-mutants.sh`, with survivors fixed or listed in `.cargo/mutants.toml` with a reason
- [ ] 4.7 `h2_uring` in `scripts/test-linux.sh`: the client against the test server on `io_uring` and `epoll`, plain and TLS
- [ ] 4.8 Review of group 4

## 5. Against real servers, and measured
- [ ] 5.1 `longshore-bench`: the differential test against an `h2` server; CPU per GiB and throughput against `h2`'s client, on one stream and on many; gathered against consecutive sends (`design.md`, *Open Questions*), decided and recorded
- [ ] 5.2 Real servers:
  - GETs over HTTP/2 from `storage.googleapis.com` (ALPN `h2`, bearer token, large and small objects, many streams)
  - hand-framed gRPC calls to Google Cloud Storage's gRPC endpoint: a unary `GetObject`, and a `ReadObject` of a large object read slowly, with its `grpc-status` trailer
  - what frame sizes, windows and SETTINGS each server sent, recorded, and the small-frame bound's defaults (`data_frame_small`, `small_frames_max`) set from them
- [ ] 5.3 Results recorded in `bench/results/`
- [ ] 5.4 Review of group 5

## 6. Documentation and close
- [ ] 6.1 `docs/h2.md`: the API, planning and sizing, lending and out-of-order giving back, flow control and directed per-stream receive (including the `ring`/`rustls` single-copy TLS receive provider exception), timers, GOAWAY and what `NotProcessed` promises, the bounds and their defaults, where this client is stricter than the RFC, the `authorization` indexing choice, and what it does not do
- [ ] 6.2 `openspec/project.md`: HTTP/2 moved out of *Not planned* to "the transport for gRPC; S3 and the XML API stay on HTTP/1.1"; the testing strategy gains the new targets
- [ ] 6.3 `openspec validate add-http2 --strict`; the no-mistakes gate; pull request referencing #89 without closing it
- [ ] 6.4 Review of group 6
