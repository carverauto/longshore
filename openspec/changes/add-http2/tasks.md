Each group ends with a review of its own diff. Its findings are fixed
before the next group starts.

## 1. Codecs
- [ ] 1.1 `crates/longshore_h2`: Apache headers, workspace lints, `publish = false`, not in the facade; the `tls` feature, needing `longshore_tls`'s `aws-lc` provider; the `sim` feature; `openspec/project.md`'s crate list
- [ ] 1.2 Frames: a reader of one frame header and payload bounds from borrowed bytes; writers for every frame type into the send area; padding; every size and flag rule of RFC 9113 §6, each failing with the code the RFC names
- [ ] 1.3 HPACK: the integer and string codecs; Huffman encoding, and decoding from a constant table; the dynamic table as fixed rings; a streaming decoder with bounded memory, decoding each field into a field buffer of `max(decoder table size, head_max)` and copying an indexed name before any eviction (RFC 7541 §4.4); an encoder with `Repeat` and `Sensitive` fields and size updates
- [ ] 1.4 Conformance: RFC 7541 Appendix C; `hpack-test-case` if its licence allows vendoring it, with the licence recorded, otherwise noted in `design.md`
- [ ] 1.5 Hegel properties: HPACK round trips with evictions and size updates, an insertion evicting the entry it names included, and the tables equal after every block; a decoder that takes any bytes within its bound; Huffman, integer and frame round trips
- [ ] 1.6 Fuzz targets `h2_frames` and `hpack_decode`
- [ ] 1.7 Criterion: HPACK encoding of a gRPC-shaped head, cold and warm; decoding a head and trailers; Huffman decoding; parsing and emitting a 16 KiB DATA frame
- [ ] 1.8 Review of group 1

## 2. TLS and receiving: the feasibility gate first
- [ ] 2.1 Feasibility gate (`design.md`, *TLS*), before anything below and before group 3, recorded in `bench/results/`:
  - spike A, AWS-LC streaming GCM: allocations with `alloc_guard` and `CRYPTO_set_mem_functions` across keying, a suite change, clearing, rekeying, opens in parts and gathered seals; throughput and CPU per GiB on 16 KiB records, on AArch64 and x86-64, for `EVP_AEAD_CTX`, a one-chunk `EVP_CIPHER_CTX` open, split opens and a gathered seal, against the stated bar. If it fails, stop and take the result to the user
  - spike B, receiving on plain TCP: sized receives, a prototype `Op::RecvSpans`, and `h2`, on `UringIo` and `PosixIo`, for frames of 64 B, 1 KiB, 16 KiB and 64 KiB, deciding by the stated rule whether 2.6 is built
- [ ] 2.2 `ClientSetup::with_alpn` and `ServerSetup::with_alpn` (and the `_using` forms where they exist); the selected protocol reported by the handshake and passed through `Stream`
- [ ] 2.3 The `aws-lc` cipher contexts: two `EVP_CIPHER_CTX`s per direction allocated at setup, keying and suite changes with a null cipher, clearing that overwrites the key schedule without freeing, freeing on drop; the existing `EVP_AEAD_CTX` path kept or dropped as spike A decides
- [ ] 2.4 `RecordOpener` (`begin_open`, `decrypt_chunk`, `finish`, padding stripped across destinations, an alert's bytes kept) and `seal_gather` on `aws-lc`, exposed through `Stream` (an opener over the staging buffer, and a gathered send naming pool spans); typed refusals on `ring` and `rustls`
- [ ] 2.5 Tests: ALPN on every provider (`h2` selected; none selected; the HTTP/1.1 client unchanged when it offers nothing); Hegel properties that any split of a record opens to the same plaintext and length as a whole open, and that any tampered byte fails `finish`; padding across destinations; an alert opened in parts; a gathered seal opening to the same content as a whole seal; keying, a suite change and clearing with `alloc_guard` and AWS-LC's allocator hooked, in a test binary of its own
- [ ] 2.6 If spike B adopts it: `Op::RecvSpans` on `UringIo` (`IORING_OP_READV`), `PosixIo` (`readv`) and `SimIo`, on the span lists of `Op::FileWriteSpans`, with the `Io` contract tests every op has, short reads included
- [ ] 2.7 `Limits` gains the `stream_rings` class (a count and a size), laid out after the other classes, registered on `UringIo`, handled by `PosixIo` and `SimIo`, checked by `Limits::validate`, and empty unless set, with the `Io` contract tests run with it set
- [ ] 2.8 Review of group 2

## 3. The connection
- [ ] 3.1 `H2Config` and `H2Config::plan`: every size of `design.md`, the default `stream_window` of the larger of `2 × MAX_FRAME_SIZE` and `2 × message_max` rounded up to a whole multiple of `MAX_FRAME_SIZE`, its composition into the owner's `Limits` (stream rings in `stream_rings`, its small buffers in the small class, the large and aligned classes untouched), and every refusal of the `http2-client` spec (the window invariants, `stream_window` at least `message_max + MAX_FRAME_SIZE`, the RFC limits on windows and frame size, windows in whole multiples of `MAX_FRAME_SIZE` and at least twice it, zero counts, `reset_ids_max >= streams_max`, `tls_records_retire`, and a TLS endpoint on a provider other than `aws-lc`), each a typed error naming the setting
- [ ] 3.2 The connection's and the stream's statecharts with `statechart!`
- [ ] 3.3 Preface and SETTINGS in both directions; acknowledgement and its timeout; the server's settings applied, a mid-stream `INITIAL_WINDOW_SIZE` change included; PUSH_PROMISE refused, with the reason in `design.md` written in `docs/h2.md`
- [ ] 3.4 Streams in fixed slots: `open`, `send`, `send_trailers`, `reset`; head validation in both directions, the RFC 9113 §8.2.1 character rules included; 1xx heads; trailers; `content-length` (exempting responses to `HEAD`, `204` and `304` with no content); event slots, with a reset dropping a waiting `Data` event and reclaiming its bytes, except a `RST_STREAM(NO_ERROR)` after the server's END_STREAM, which delivers the response and ends the stream with `End { request_cut: true }`
- [ ] 3.5 Closed streams (`design.md`, *Closed streams*): `STREAM_CLOSED` for DATA or HEADERS on a stream the server ended; the `reset_ids_max` ring filled when the client sends RST_STREAM, with its uncredited sent bytes; in-flight frames on reset streams tolerated; forgotten (odd) ids tolerated and counted; idle ids (every even id, and odd ids above the highest opened) refused for every frame but PRIORITY, which is ignored and counted; a test of a cancellation burst larger than `reset_ids_max` followed by late HEADERS
- [ ] 3.6 Receive: non-DATA frames consumed in pieces through the connection buffer (header blocks into HPACK, SETTINGS by entry, GOAWAY's first 128 bytes of debug data, unknown frames discarded); DATA data bytes into each stream's ring with no copy, on plain TCP by sized receives (or `Op::RecvSpans`, if 2.6 was built) and over TLS through the record opener, with provisional parsing only to choose destinations and every protocol action after the tag verifies; lending ranges and in-order `give_back`; windows credited by reclaimed and discarded bytes; the WINDOW_UPDATE rule of `design.md`, crediting in whole frames, its third trigger included; tests for `PADDED` DATA over plain TCP and TLS, a record holding parts of several streams' frames, and a tampered record
- [ ] 3.7 Send: the send area, batches in the order control, HEADERS, DATA in turn; payloads sent from the caller's registered buffers, and over TLS sealed with their frame headers into one record by `seal_gather`
- [ ] 3.8 Time: PING keepalive and timeout; stream deadlines; age and request limits; GOAWAY received (draining, `NotProcessed`, lower last ids) and sent; `REFUSED_STREAM`; `too_many_pings` backoff, capped at `idle_ping_max` and reset after `idle_ping_reset_after`; stream ids exhausted; TLS retirement at `tls_records_retire`, two sent records held back, and `TlsRecordLimit` at the hard limit
- [ ] 3.9 The bounds table, every rate limit per interval on the client's clock: `block_max`, `ping_acks_max`, `settings_max`, `resets_max`, `empty_data_max`, and `small_frames_max` counting every frame outside the exemptions of `design.md` (with `data_frame_small`, `window_update_small`, and each send window's high-water mark), its allowance growing by one per `small_frame_bytes` of data received in the interval; over TLS, short records beyond one per frame against `small_records_max` with the same growth; every limit a setting with a default, counted in diagnostics, and its breach ending the connection with the code shown
- [ ] 3.10 Endpoints and connections per endpoint: a stream opens on a connection with a free slot under the server's `MAX_CONCURRENT_STREAMS`, or a new connection is made, or `open` is refused with a reason
- [ ] 3.11 Hegel properties: flow-control and stream-ring accounting (in-order give-back, resets, wrap-around, windows left in whole frames); the small-frame count against the exemptions and the allowance, and the short-record count for any split of frames into records; stream states against RFC 9113 §5.1
- [ ] 3.12 Review of group 3

## 4. Test server and checks on the simulator
- [ ] 4.1 The test server behind `sim`: a server connection over `Io`, plain and TLS with ALPN, scriptable responses, trailers and streaming both ways, a misbehaving mode for every row of the bounds table and every protocol error, a response followed by `RST_STREAM(NO_ERROR)`, and a mode that sends only whole frames, waiting for room for one
- [ ] 4.2 Simulation tests on `SimIo` with seeded network faults and deterministic trace hashes: unary-shaped and long-lived streams; many streams on one connection; window starvation; a slow consumer, and one holding a message (fills only its own ring, with PING and other streams continuing); GOAWAY at every point of a stream; keepalive timeout; TLS retirement; TLS and cleartext
- [ ] 4.3 Fuzz target `h2_connection`: a client fed arbitrary server bytes after a valid preface, ending in events or a connection error, within its bounds
- [ ] 4.4 The exploration (`model-checking`, *HTTP/2 connection explored*) in `scripts/test-explore.sh`, with its deliberate bugs under `--cfg longshore_mutant`, each found; coverage of the stream statechart
- [ ] 4.5 `alloc_guard`: the steady state with the heap sealed, and over TLS in a test binary that also hooks AWS-LC's allocator
- [ ] 4.6 `cargo-mutants` over `longshore_h2` in `scripts/test-mutants.sh`, with survivors fixed or listed in `.cargo/mutants.toml` with a reason
- [ ] 4.7 `h2_uring` in `scripts/test-linux.sh`: the client against the test server on `io_uring` and `epoll`, plain and TLS
- [ ] 4.8 Review of group 4

## 5. Against real servers, and measured
- [ ] 5.1 `longshore-bench`: the differential test against an `h2` server; CPU per GiB and throughput against `h2`'s client, on one stream and on many; gathered against consecutive sends on plain TCP (`design.md`, *Open Questions*), decided and recorded
- [ ] 5.2 Real servers:
  - GETs over HTTP/2 from `storage.googleapis.com` (ALPN `h2`, bearer token, large and small objects, many streams)
  - hand-framed gRPC calls to Google Cloud Storage's gRPC endpoint: a unary `GetObject`, and a `ReadObject` of a large object read slowly, with its `grpc-status` trailer
  - what frame sizes, windows and SETTINGS each server sent, recorded; and whether any server sent a TLS handshake message after the handshake on a long transfer (a KeyUpdate makes #91 come before `add-gcs-grpc`)
  - the defaults of `data_frame_small`, `window_update_small`, `small_frames_max`, `small_records_max` and `small_frame_bytes` calibrated from downloads, bursts of many small unary calls, and cancellations, starting from the measurements in `design.md`, *Evidence from real servers* (probes in `bench/spikes/h2live/`, results in `bench/results/h2-live-gfe-s3-2026-12-09.md`)
- [ ] 5.3 Results recorded in `bench/results/`
- [ ] 5.4 Review of group 5

## 6. Documentation and close
- [ ] 6.1 `docs/h2.md`: the API, planning and sizing (the `stream_rings` class and how a plan composes into `Limits`, the memory formula, `RLIMIT_MEMLOCK`, and the worked Google Cloud Storage sizing), lending and in-order giving back, flow control and directed receive, TLS on `aws-lc` only and why, timers, GOAWAY and what `NotProcessed` promises, closed streams, TLS retirement, the bounds and their defaults, where this client is stricter than the RFC (PUSH_PROMISE), the `authorization` indexing choice, and what it does not do
- [ ] 6.2 `openspec/project.md`: HTTP/2 moved out of *Not planned* to "the transport for gRPC; S3 and the XML API stay on HTTP/1.1"; the testing strategy gains the new targets
- [ ] 6.3 `openspec validate add-http2 --strict`; the pull request referencing #89 without closing it
- [ ] 6.4 Review of group 6
