## Context
HTTP/2 is needed for gRPC (issue #89), and gRPC is needed for Google
Cloud Storage's `google.storage.v2` API (zonal buckets, appendable
objects, `BidiReadObject`). This change builds HTTP/2 alone. `add-grpc`
and `add-gcs-grpc` follow it, and the design here is shaped by what they
will ask of it:

- **Trailers.** gRPC's status arrives in a trailing HEADERS frame, and a
  call without one has failed.
- **Many streams on one connection, some long-lived.** A
  `BidiWriteObject` or `BidiReadObject` stream lives for minutes
  alongside short unary calls, so per-stream flow control is what
  isolates them.
- **Messages that span frames.** A Google Cloud Storage read response
  carries up to 2 MiB of content with a CRC-32C after it. The gRPC layer
  holds a whole message before it hands the content on, so a stream must
  be able to keep several frames' payloads lent at once.
- **Knowing what is safe to send again.** GOAWAY's last stream id and
  `REFUSED_STREAM` say which calls the server never processed.
- **A bearer token on every call.** A Google token is about 1 KiB, and
  HPACK indexing sends it once per connection.

What exists: `longshore_stream::Stream` (one connection's byte stream over
`Io`, plain or TLS, whose TLS receive opens records into a destination
the owner chooses); the HTTP/1.1 client's pool (`longshore_http_client`),
whose planning, timers and retirement are the model for this one;
`longshore_tls` handshakes through rustls with no ALPN; `statechart!`;
the explorer and its `--cfg longshore_mutant` bugs; and `alloc_guard`.

## Goals / Non-Goals
- Goals:
  - an HTTP/2 client that a gRPC layer can be built on without changing
    it
  - every first principle held on plain TCP and on the default `aws-lc`
    TLS provider (with the `ring`/`rustls` single-copy TLS receive
    exception documented)
  - RFC 9113 and RFC 7541 followed wherever they say MUST, and the
    places where this client is stricter written down
  - bounded memory and CPU against any server
  - checked against real servers (Google's front end, over its XML
    and gRPC endpoints) before `add-grpc` starts
- Non-Goals:
  - an HTTP/2 server for users; the server here is a test fixture behind
    `sim`, like the S3 test server
  - HTTP/2 for S3 or for Google Cloud Storage's XML API
  - server push
  - PRIORITY and RFC 9218 priorities
  - the `Upgrade: h2c` dance
  - extended CONNECT
  - HTTP/3
  - gRPC itself

## Decisions

### Written in-tree, not `h2`
- Decision: HTTP/2 and HPACK are written in a new crate, `longshore_h2`,
  as a state machine without I/O over `Stream` and `Io`, as the HTTP/1.1
  client is.
- Why: `h2` runs on `tokio` (`AsyncRead`/`AsyncWrite`, wakers), allocates
  `Bytes` and `HeaderMap`s per frame and per head, and owns its buffers.
  Driving it from the ring would need a runtime shim (principle 1), it
  would allocate on the data path (principle 2), it could not lend
  payloads from registered buffers (principle 3), and it could not run in
  the simulator under the explorer (principle 5).
- Alternatives considered:
  - `h2` behind a single-threaded executor shim: it still allocates per
    frame and copies every payload into `Bytes`.
  - The C `nghttp2` library, which is sans-I/O: it has callbacks that
    allocate through a pluggable allocator, a C dependency, and its own
    copy of each DATA payload unless its zero-copy send hooks are used.
    Its state is out of reach of the explorer's digests.
  - grpc-core: threads, its own event engine, and a C++ build.
- `h2` remains useful as an oracle. It is used in `longshore-bench` only,
  as the server in a differential test and as the comparison in
  benchmarks, and it is never a dependency of a published crate.

### Where it lives, and how it is driven
- Decision: `longshore_h2` depends on `longshore_common`,
  `longshore_stream`, `longshore_statechart`, and on `longshore_tls`
  behind the `tls` feature, with the same provider features as
  `longshore_http_client`. It is `publish = false` and not re-exported by
  the facade until `add-grpc` ships on it.
- Decision: `H2Config::plan` sizes everything at build:
  - endpoints and connections per endpoint
  - streams per connection (`streams_max`) and a fixed ring of recently
    locally-reset stream ids (`reset_ids_max`, default `max(64,
    streams_max)`, entry added when the client sends `RST_STREAM`, each
    entry holding the stream id and its remaining uncredited sent bytes)
  - the encoder and decoder table sizes
  - the largest head accepted (`head_max`, in HPACK's bytes per field:
    name + value + 32)
  - the per-connection receive buffer (sized to hold at least a full TLS
    record's plaintext, for frame headers, HEADERS/CONTINUATION blocks
    and control frames), the TLS ciphertext staging buffer (at least one
    maximum TLS record when TLS is on), the largest message a caller
    holds lent whole (`message_max`), and the stream and connection
    windows (`stream_window`, `connection_window`), with each stream's
    receive ring sized to `stream_window`
  - the send area for frame headers and header blocks
  - the bounds of the section on bounds against a hostile server below

  A plan that breaks the sizing invariants (see the section on flow
  control) is refused with a typed error that names the setting.
- Decision: `H2` is driven like `Net` and `Files`. The owner routes `Io`
  completions to it and calls `tick` with its clock, and it reports
  outcomes from `poll`. Calls take a caller token:
  - `open(endpoint, head, end_stream) -> Result<StreamRef, Refusal>`
  - `send(stream, segments, end_stream)` and `send_trailers(stream, head)`
  - `reset(stream, code)`
  - `give_back(segment)`

  Events are `Head`, `Data(segments)`, `Trailers`, `End`,
  `Reset { code, by }` and `NotProcessed` (the server never processed
  the stream). Each stream has a small fixed set of event slots, which
  cannot overflow. A stream's data is contiguous in its receive ring, so
  new data that arrives while a `Data` event is still waiting to be
  polled extends that event instead of taking a new slot, and the rest
  happen at most once per stream (`Head`, `Trailers`, and one of `End`,
  `Reset` or `NotProcessed`; 1xx heads are skipped). The connection
  never has to stop reading because a caller is slow to poll.

### The connection
- The client sends the preface and its SETTINGS:
  - `ENABLE_PUSH = 0`
  - `MAX_CONCURRENT_STREAMS = 0`: the server opens no streams to a client
  - `INITIAL_WINDOW_SIZE`, `MAX_FRAME_SIZE`, `HEADER_TABLE_SIZE` and
    `MAX_HEADER_LIST_SIZE` from the plan

  It then raises the connection window with a WINDOW_UPDATE on stream 0,
  because SETTINGS cannot. Requests may follow at once, under the
  server's defaults until its SETTINGS arrive.
- Our settings apply to the server only once it acknowledges them. Until
  then the decoder holds at least the default 4096-byte table, and our
  windows are never smaller than the defaults. No acknowledgement before
  the plan's `settings_timeout` ends the connection with
  `SETTINGS_TIMEOUT`.
- The server's settings are applied when they arrive:
  - `MAX_CONCURRENT_STREAMS` caps the slots in use, below `streams_max`.
  - A change to `INITIAL_WINDOW_SIZE` moves every open stream's send
    window by the difference, and may leave it negative (RFC 9113
    §6.9.2).
  - `MAX_FRAME_SIZE` bounds our frames.
  - `HEADER_TABLE_SIZE` bounds our encoder's table. Our encoder then
    emits a size update at the start of its next block.
  - `MAX_HEADER_LIST_SIZE` is checked before a head is sent, and a head
    over it is refused locally.
- Stream ids are odd and increasing. When the next id would pass
  `2^31 - 1` the connection is retired and a new one opened.
- Each frame type is handled as follows:
  - Unknown frame types are ignored.
  - PRIORITY frames are accepted and ignored.
  - PUSH_PROMISE is a connection error (`PROTOCOL_ERROR`), since push is
    disabled.
  - Frames for a closed stream — whether the stream still holds its
    slot, has an entry in the fixed `reset_ids_max` ring (added when the
    client sends `RST_STREAM`), was evicted from that ring, or closed
    after the server's `END_STREAM` or peer `RST_STREAM` — are
    tolerated: `DATA` is discarded through the connection buffer and
    credited back to the connection window, `HEADERS` and `CONTINUATION`
    are still HPACK-decoded (RFC 9113 §4.3 requires decoding every field
    block so the dynamic table stays in step) and dropped, and those
    closed-stream frames count toward `small_frames_max`. For
    `WINDOW_UPDATE`, a server may still credit while the client uploads
    after the server's `END_STREAM` (when the stream is `half-closed
    (remote)` and still holds its slot, so credit-restoring updates are
    exempt); once a stream that was not locally reset releases its slot,
    late `WINDOW_UPDATE`s — which RFC 9113 §5.1 permits only briefly
    after `END_STREAM` — count toward `small_frames_max`.
  - A frame for an idle stream id is a connection error.
- Responses are checked:
  - exactly one `:status`, and no other pseudo-header
  - lowercase names
  - none of the connection-specific fields (`connection`, `keep-alive`,
    `proxy-connection`, `transfer-encoding`, `upgrade`)
  - `content-length`, when present, equal to the DATA received, except
    on responses defined to have no content (RFC 9110 §6.4.1: responses
    to `HEAD`, `204`, and `304`), which may carry a `content-length`
    with no DATA (RFC 9113 §8.1.1)
  - trailers with no pseudo-headers
  - 1xx heads skipped; 101 is an error

  A breach is a stream error (`PROTOCOL_ERROR`), as RFC 9113 §8.1.1
  asks. Requests are checked the same way before they are sent, without
  the no-content exemption, and `te` may only be `trailers`.
- A stream's states (idle, open, half-closed local and remote, closed)
  and a connection's life (connecting, handshaking, preface sent,
  settled, draining, closed) are declared with `statechart!`. The
  reserved states cannot be reached with push disabled, and are left
  out. The explorer's coverage of the stream chart is its coverage map
  (`model-checking`, *Coverage from a statechart*).

### HPACK
- The decoder is streaming. It decodes a header block as its HEADERS and
  CONTINUATION frames arrive. It keeps the dynamic table, plus at most
  one field it is part way through, so its memory is bounded by the
  table size and `head_max`, whatever the block's length.
- A head over `head_max` is still decoded to its end: its fields are
  discarded, but its table insertions are applied, because the table
  must stay in step with the server's encoder. The stream is then reset
  (`CANCEL`) and reported as `HeadTooLarge`.
- Huffman decoding walks a constant table of nibble transitions, so it
  never allocates and never branches on the data more than once a
  nibble. The checks of RFC 7541 §5.2 are applied: EOS is refused, and
  padding must be the EOS prefix and shorter than 8 bits.
- The dynamic table is a ring of bytes plus a ring of entry offsets, both
  sized when the plan is made. An entry larger than the table empties it,
  which RFC 7541 §4.4 allows and which is not an error.
- The encoder keeps a dynamic table of its own. It inserts only fields
  marked `Repeat` by the caller (`:authority`, `authorization`,
  `content-type`, `te`, `user-agent`, and in gRPC's case
  `x-goog-request-params`). Everything else is sent as a literal without
  indexing. Fields marked `Sensitive` are sent never-indexed (RFC 7541
  §7.1.3).
  - Why index `authorization`: a Google access token is about 1 KiB on
    every call. §7.1.3's concern is guessing short, low-entropy secrets
    through compression ratios, and a bearer token is long and random.
    The caller can still mark any field `Sensitive`.
- Huffman is used on send when it is shorter, which is the RFC's own
  choice.

### Flow control and the zero-copy rule
- Received DATA payloads are not copied on plain TCP or on the default
  `aws-lc` TLS provider. Frame headers, HEADERS/CONTINUATION blocks,
  control frames, HTTP/2 DATA `Pad Length` bytes and trailing HTTP/2
  padding land in a per-connection receive buffer holding at least a
  full TLS record's plaintext. Each stream has its own receive ring,
  sized to `stream_window`. After a DATA frame header (and, if `PADDED`,
  its `Pad Length` byte) is parsed, only its data bytes (`frame length -
  1 - Pad Length` when `PADDED`) land straight in that stream's ring,
  mirroring how the HTTP/1.1 client receives bodies straight into the
  caller's buffer:
  - On plain TCP, receives are sized exactly so that no data byte lands
    in the connection buffer: 9 bytes for a frame header, the frame's
    length for a control frame, ignored frame or header block, and 1
    byte for a `Pad Length`. A DATA frame carrying data therefore costs
    two receives (three when `PADDED` with a zero `Pad Length`, four
    when the padding is non-empty, and one more when its data wraps the
    ring), and other frames cost two (one when their payload is empty).
    Task 2.4 measures that cost, and the small-frame bound in the bounds
    table keeps a server from multiplying it with tiny or unsolicited
    frames that do not answer client traffic.
  - The sized receive into a stream's ring applies only
    once the frame header and (when `PADDED`) its `Pad Length` byte have
    been consumed via a separate 1-byte receive into the connection
    buffer, so the next byte is a data byte; the connection then issues
    a receive sized to the remaining data bytes (not counting HTTP/2
    padding), bounded by the writable free space in that stream's ring
    (received in two parts when crossing the end of the ring), and
    receives any trailing HTTP/2 padding into the connection buffer to
    discard it.
  - Over TLS, ciphertext is received into a per-connection TLS staging
    buffer (at least one maximum TLS record), and the per-connection
    receive buffer holds at least a full record's plaintext. Only once
    the current frame's header and (when `PADDED`) its `Pad Length` byte
    have already been consumed (so the next plaintext byte is a data
    byte), and the remaining data bytes (excluding any HTTP/2 padding)
    cover the record (assuming no TLS padding) and fit in that
    destination's writable free space with room for the TLS 1.3 inner
    content-type byte, TLS padding and (on `rustls`) tag, does the
    connection keep using the existing AEAD open. Otherwise — including
    when a record begins at a frame header or at a `PADDED` DATA frame's
    `Pad Length` byte, contains an embedded frame header or HTTP/2 DATA
    padding, wraps the end of a stream's ring, or has trailing bytes
    overflowing a stream ring's writable free space into the connection
    buffer — `aws-lc` (the default provider) opens it progressively with
    AWS-LC's streaming GCM through the EVP cipher interface (`EVP_aes_128_gcm` / `EVP_aes_256_gcm`): one
    `EVP_DecryptUpdate` per destination, each writing to its own output
    pointer within writable free space (never past it and never over
    lent bytes), then `EVP_DecryptFinal` verifies the tag, with no
    hand-written crypto.
  - Because TLS 1.3 padding length is known only after decryption,
    destination lengths are chosen assuming no TLS padding, and the
    inner content-type byte, TLS padding (and with `rustls` the tag) may
    land as scratch in a destination's writable free space. On `aws-lc`,
    a frame header decrypted inside a record — and, for a `PADDED` DATA
    frame, its `Pad Length` byte decrypted into the connection buffer —
    is parsed provisionally, only to choose subsequent destinations
    within writable free space: only the data bytes (`frame length - 1 -
    Pad Length`) are directed to the stream's ring, while trailing
    HTTP/2 padding goes to the connection buffer; a header or
    `Pad Length` whose provisional parse fails, or that names a closed
    stream or a stream without room in its ring, sends the rest of the
    record to the connection buffer. All protocol action — errors, state
    changes, window and lending accounting — waits until
    `EVP_DecryptFinal` verifies the tag; a failed tag discards every
    write and ends the connection with a fatal TLS error. This is safe
    because tampered bytes can only steer where decrypted bytes land
    within writable free space, never over lent bytes, and nothing acts
    on them before verification. Once the tag verifies, trailing TLS
    padding and the content-type byte are stripped so bytes past the
    real content are neither lent nor counted as payload. Principle 3
    holds fully on `aws-lc`.
  - On `ring` and `rustls`, which decrypt only in place, every received
    TLS byte is copied once: the existing open copies ciphertext into
    the destination before opening in place, and a straddling record is
    opened in place in the TLS staging buffer with its parts copied out
    to their destinations, without allocating once keys are set. This is
    a documented provider exception, next to `rustls`'s existing
    per-record allocation; principle 3 holds fully on `aws-lc` only.
  - HTTP/2 DATA padding (`Pad Length` and trailing padding) and DATA for
    closed or reset streams are discarded through the connection buffer
    and never enter a stream's ring.
- Segments lent to the caller are ranges `(BufId, offset, len)` of the
  stream's own receive ring (a payload crossing the end of the ring is
  lent as two ranges). Segments may be given back in any order, but the
  ring is reclaimed only from its oldest lent byte: giving back a newer
  segment marks it returned without reclaiming space until older
  segments ahead of it are also given back. A stream's window is
  credited only by reclaimed bytes or discarded HTTP/2 DATA padding
  (`Pad Length` and trailing padding), not by out-of-order given-back
  bytes. A connection's window is credited by bytes reclaimed from
  stream rings or discarded (closed or reset streams, HTTP/2 DATA
  `Pad Length` and padding). No window is ever advertised past the
  writable free space of its stream's ring. A stream's slot and receive
  ring are not reused until the stream is closed and all of its lent
  segments have been given back.
- Credits go out in WINDOW_UPDATE frames once half a stream window has
  accumulated, or sooner when the remaining stream or connection window
  falls below `message_max`, so tiny updates are avoided without
  stalling a stream holding a full message.
- A slow consumer, or one holding an old segment while giving back
  newer ones, fills only its own stream's ring and stalls only its own
  stream once its window is spent. PING, control frames and other
  streams keep working through the connection buffer and their own
  rings.
- Invariants that `H2Config::plan` checks, refusing any breach with a
  typed error that names the setting:
  - **Connection window:** `connection_window >= streams_max × stream_window`,
    so slow consumers holding their full stream windows cannot exhaust
    the shared connection window and starve another stream.
  - **Stream window:** `stream_window >= message_max`, where
    `message_max` is the largest message a caller holds lent whole
    before giving back (set by the gRPC layer: about 2 MiB plus framing
    for Google Cloud Storage), so a stream cannot deadlock waiting for
    the rest of a message while the server waits for window.
  - **RFC default floor:** `stream_window >= 65,535` (the RFC 9113
    §6.9.2 default initial window), because the server may send up to
    65,535 bytes on a stream before it acknowledges our SETTINGS; with
    `connection_window >= streams_max × stream_window` this also keeps
    the connection window at or above the RFC default.
  - **Reset-id ring:** `reset_ids_max >= streams_max`, so cancelling up
    to a full connection of concurrent streams keeps every locally-reset
    stream's id and remaining uncredited sent bytes in the ring.

  Receive memory per connection is `streams_max × stream_window` plus
  the per-connection receive buffer (at least a full record's plaintext)
  plus (over TLS) the TLS ciphertext staging buffer (at least one
  maximum TLS record). Callers trade that memory cost by planning fewer
  streams per connection and more connections.
  - Alternatives considered:
    - Lend segments from a shared receive buffer ring. Partially filled
      receives (one MSS or one TLS record per completion) pin whole ring
      buffers and can exhaust the ring well below `stream_window`,
      forcing either large over-provisioning, copying, or resetting
      healthy streams holding a large gRPC message.
    - Copy payloads out of a shared receive buffer into per-stream
      areas. This breaks principle 3 on the default path.
    - Stop reading the socket when one consumer is slow. This stalls
      every stream, PING included, behind one slow consumer.
- Sending: frame headers and header blocks are written into the
  connection's send area. DATA payloads are sent from the caller's
  registered buffers, and over TLS sealed from them, as HTTP/1.1 bodies
  are. A caller's buffer stays lent until the completion that covers its
  last byte. One send is in flight per connection, as with `Stream`
  today. Each send carries a batch:
  1. control frames first (SETTINGS ACK, PING ACK, RST_STREAM,
     WINDOW_UPDATE)
  2. then HEADERS
  3. then DATA, taken from the streams that have window, in turn, one
     frame each

  Whether a batch is sent as one gathered send or as consecutive sends
  is measured in task 5.1 and decided there.
- Window arithmetic is checked: an increment of 0 is `PROTOCOL_ERROR`,
  and a window past `2^31 - 1` is `FLOW_CONTROL_ERROR`, at the stream or
  connection level as §6.9 places them.

### Time, keepalive and retirement (principle 6)
- Every deadline and rate-limit window is on the client's clock, and is
  checked on `tick`:
  - the SETTINGS acknowledgement
  - a keepalive PING after `idle_ping` with no frames, and the connection
    closed if no ACK comes within `ping_timeout`
  - a stream's own deadline, reset with `CANCEL` when it passes
  - the connection's age and request count, after which it is retired as
    the HTTP/1.1 pool retires its connections
  - the per-interval windows for the rate limits in the bounds table
    below (so tick frequency remains the owner's choice)
- A GOAWAY from the server marks its connection as draining. No new
  stream opens on it. Streams above its last stream id are reported
  `NotProcessed`, and the ones below it run to their end. A later
  GOAWAY can only lower the last id. `ENHANCE_YOUR_CALM` with
  `too_many_pings` doubles that endpoint's `idle_ping` for the next
  connection.
- `REFUSED_STREAM` is reported `NotProcessed` too. Every other reset or
  loss is reported as such, and `longshore_h2` sends nothing again on its
  own: whether a request may be repeated is the caller's to decide.
- Retiring a connection: GOAWAY with the highest stream id processed
  (none, for a client, so 0), and close once its streams end.

### Bounds against a hostile server
Each bound is counted in the connection's diagnostics, and a breach ends
the connection with GOAWAY and the code shown. Each limit is a setting
with a default, and every rate limit below is measured per planned
interval on the client's clock rather than per `tick`, since tick
frequency is the owner's choice.

Receiving each frame with sized receives means the CPU a connection
costs grows with the number of frames, not the number of bytes. A
server that sends tiny or unsolicited frames — 1-byte DATA frames,
`PADDED` DATA frames with zero data bytes, 5-byte PRIORITY frames,
zero-length frames of an unknown type, repeated `1xx` response heads,
unsolicited `PING` or `SETTINGS` ACKs, repeated `GOAWAY` frames, or
`WINDOW_UPDATE` frames that raise a window above its high-water mark —
would otherwise multiply per-frame receive cost while staying inside
every window and every per-type limit. The small-frame bound
(`small_frames_max`, per interval on the client's clock) counts every
received frame **except** this exact list of exemptions (while keeping
the existing PING, SETTINGS, RST_STREAM and empty-DATA limits in place):
- a `DATA` frame on a non-closed stream carrying at least
  `data_frame_small` data bytes (not counting HTTP/2 padding, so
  `PADDED` DATA with fewer than `data_frame_small` data bytes —
  including zero data bytes — and `DATA` on a closed stream are counted)
- a `WINDOW_UPDATE` that only restores credit for uncredited bytes the
  client actually sent:
  - on stream 0 or on any stream still holding its slot (in any state:
    open, half-closed local, half-closed remote, or closed), one that
    keeps that window at or below its high-water mark. Each send
    window's high-water mark is initialized to 65,535 on stream 0 and to
    the peer's `INITIAL_WINDOW_SIZE` on each stream, shifted by any
    `INITIAL_WINDOW_SIZE` change, and moved up to the new window size
    whenever a counted window-raising `WINDOW_UPDATE` raises the window
    above it (so a server's one-time startup `WINDOW_UPDATE` counts once
    and later credits up to that high-water mark are exempt; any credit
    beyond uncredited sent bytes counts)
  - on a locally-reset stream, whose entry is added to the fixed
    `reset_ids_max` ring (default `max(64, streams_max)`, sized in
    `H2Config::plan`) when the client sends `RST_STREAM`, while its
    entry remains in the ring and only up to that entry's remaining
    uncredited sent bytes (which decrement as credits arrive); once the
    entry is evicted, or for credit beyond those bytes, the frame counts
    toward `small_frames_max`. For streams that were not locally reset,
    while a server may still send `WINDOW_UPDATE` while the client
    uploads after the server's `END_STREAM` (the stream is `half-closed
    (remote)` and still holds its slot), RFC 9113 §5.1 permits late
    `WINDOW_UPDATE`s only briefly after `END_STREAM`, and any such late
    `WINDOW_UPDATE` counts toward `small_frames_max` once the slot is
    released
- an ACK matching the client's own outstanding `PING` or `SETTINGS`
  (unsolicited ACKs are counted)
- an active stream's final (non-1xx) response head and its trailers
  (including any `CONTINUATION` frames completing them, already bounded
  by `block_max`; late `HEADERS`/`CONTINUATION` on a closed stream are
  still HPACK-decoded and dropped, and count toward `small_frames_max`)

Because credit-restoring `WINDOW_UPDATE`s are exempt, upload flow-control
credits themselves cannot trip `small_frames_max` (server-initiated
`PING` and `SETTINGS` frames arriving during an upload still count and
are also governed by their own bounds). Bursts of many small unary calls
(each carrying a `DATA` frame shorter than `data_frame_small`) and
cancellations do count frames, so task 5.2 calibrates
`data_frame_small` and `small_frames_max` against downloads, bursts of
many small unary calls, and cancellations.

| What | Limit | Code |
|---|---|---|
| CONTINUATION frames and bytes in one header block | `block_max` | `ENHANCE_YOUR_CALM` |
| PING frames not yet answered | `ping_acks_max`, one per interval budget | `ENHANCE_YOUR_CALM` |
| SETTINGS frames per interval | `settings_max` | `ENHANCE_YOUR_CALM` |
| Empty DATA frames without END_STREAM, per stream | `empty_data_max` | `ENHANCE_YOUR_CALM` |
| Every received frame per interval except the exact exemptions above (`DATA` >= `data_frame_small` data bytes on a non-closed stream, credit-restoring `WINDOW_UPDATE` for uncredited sent bytes on stream 0, any stream holding its slot, or a locally-reset stream in the `reset_ids_max` ring, matching `PING`/`SETTINGS` ACK, active stream's final non-1xx head and trailers) | `small_frames_max` | `ENHANCE_YOUR_CALM` |
| RST_STREAM frames per interval | `resets_max` | `ENHANCE_YOUR_CALM` |
| A table size update above what was advertised | — | `COMPRESSION_ERROR` |
| A frame above our `MAX_FRAME_SIZE` | — | `FRAME_SIZE_ERROR` |

### TLS: ALPN and scatter open
- `ClientSetup` gains `with_alpn(&[&[u8]])` (rustls' `alpn_protocols`),
  and the handshake reports the protocol selected. When `h2` is required
  and not selected, `H2` closes the connection and reports
  `Refusal::NoAlpn`. Rustls rejects a server that selects a protocol the
  client never offered.
- `ServerSetup` gains the same, for the test server. The HTTP/1.1 client
  offers nothing and is unchanged.
- `longshore_tls` gains scatter open across `aws-lc`, `ring` and
  `rustls`, while keeping the existing AEAD open only once the current
  frame's header and (when `PADDED`) its `Pad Length` byte have already
  been consumed (so the next plaintext byte is a data byte) and the
  remaining data bytes (excluding any HTTP/2 padding) cover the record
  (assuming no TLS padding) and fit in one destination's writable free
  space (with room for the type byte, TLS padding and, on `rustls`,
  tag); otherwise (including when a record begins at a frame header or
  at a `PADDED` DATA frame's `Pad Length` byte) scatter open is used.
  The connection buffer holds at least a full record's plaintext:
  - On `aws-lc`, a straddling record is opened progressively with
    AWS-LC's streaming GCM through the EVP cipher interface
    (`EVP_aes_128_gcm` / `EVP_aes_256_gcm`): one `EVP_DecryptUpdate` per
    destination within writable free space (assuming no TLS padding),
    then `EVP_DecryptFinal` to verify the tag (no hand-written crypto).
    A frame header decrypted inside a record — and, for a `PADDED` DATA
    frame, its `Pad Length` byte decrypted into the connection buffer —
    is parsed provisionally, only to choose destinations within writable
    free space (directing only `frame length - 1 - Pad Length` data
    bytes to the stream's ring and trailing HTTP/2 padding to the
    connection buffer); a header or `Pad Length` whose parse fails, or
    that names a closed stream or a stream without room in its ring,
    sends the rest of the record to the connection buffer. The TLS 1.3
    inner content-type byte and TLS padding may land as scratch in a
    destination's writable free space, never past it and never over lent
    bytes. All protocol action (errors, state changes, window and
    lending accounting) waits until the tag verifies; a failed tag
    discards every write and ends the connection with a fatal TLS error.
    This is safe because tampered bytes can only steer where decrypted
    bytes land within writable free space, never over lent bytes, and
    nothing acts on them before verification. After the tag verifies,
    trailing TLS padding and the type byte are stripped so bytes past
    the real content are not lent and not counted as payload.
  - On `ring` and `rustls`, every received TLS byte is copied once (the
    existing open copies ciphertext into the destination before opening
    in place, and a straddling record is opened in place in the TLS
    staging buffer with its parts copied out to their destinations — a
    documented provider exception alongside `rustls`'s per-record
    allocation; principle 3 holds fully on `aws-lc` only).
  - Across all three providers, scatter open allocates nothing once keys
    are set. `longshore_stream::Stream` exposes it to its owner.
  - Task 2.4 is a feasibility gate before group 3 confirming streaming
    GCM is reachable through `aws-lc-sys` and measuring its cost against
    the existing AEAD open, including splits at in-record frame headers.
    If the gate fails, the fallback is a bounded copy of straddling
    bytes on every provider, with principle 3 noted as not fully holding
    over TLS.
- Cleartext HTTP/2 uses prior knowledge (RFC 9113 §3.3), as gRPC
  expects of local servers and test fixtures. The `Upgrade` from HTTP/1.1 was
  deprecated by RFC 9113 and is not built.

### Testing (what each tool is for)
- **Hegel** property tests, on the codecs and the accounting:
  - HPACK: encode then decode is the identity, with any sequence of
    fields, size updates and evictions, and the two tables are equal
    after every block.
  - The decoder takes any bytes within its memory bound, and ends in a
    value or an error and never a panic.
  - Huffman round trips.
  - The HPACK integer codec and frame encode and decode round trip.
  - Flow control and stream rings: any sequence of sends, receives
    (including payloads wrapping the end of a stream's ring), give-backs
    in any order, settings changes and updates keeps every window within
    `[-2^31, 2^31 - 1]`, keeps `advertised = received + window`, credits
    windows only by bytes reclaimed from the oldest lent byte (or
    discarded), never advertises a window past the writable free space
    of its stream's ring, and never lands one stream's bytes in another
    stream's area.
  - Stream states: any sequence of frames gives the state RFC 9113
    §5.1's table gives.
- **Conformance**: RFC 7541 Appendix C, and a vendored copy of the
  `http2jp/hpack-test-case` stories, if its licence allows (task 1.4
  checks), decoded and re-encoded.
- **Fuzz** (`fuzz/`): `h2_frames`, `hpack_decode`, and `h2_connection`
  (a client fed arbitrary server bytes after a valid preface, which must
  end in events or a connection error, within its bounds and with no
  allocation).
- **Simulation**: the client against the test server on `SimIo`:
  - with seeded network faults
  - with a scripted misbehaving server (every row of the bounds table,
    every protocol error the RFC names, window starvation, a mid-stream
    `INITIAL_WINDOW_SIZE` cut, GOAWAY at every point of a stream)
  - with deterministic trace hashes
- **Stateright** (`model-checking`): the connection explored against the
  test server, with deliberate bugs each found.
- **`cargo-mutants`** over `longshore_h2`, configured beside the cache's
  in `.cargo/mutants.toml`.
- **`alloc_guard`**: the steady state (streams opened, data both ways,
  trailers, PINGs, resets, a GOAWAY and its drain) runs with the heap
  sealed. The TLS handshake is the existing exception.
- **Real kernels**: `h2_uring` in `scripts/test-linux.sh`, the client and
  the test server on `io_uring` and on `epoll`, plain and TLS.
- **Differential**: in `longshore-bench`, the same scripted exchanges
  against the in-tree test server and against an `h2` server, with the
  same events required from both.
- **Loom: not here.** `longshore_h2` is driven by one thread and shares
  nothing between threads. The first state that crosses threads is
  `add-grpc`'s shareable client over `longshore_mailbox`, and its loom
  models and linearizability checks belong to that change.
- **Criterion**: HPACK encoding of a gRPC-shaped request head, cold and
  with the table warm; decoding a response head and trailers; Huffman
  decoding; parsing and emitting a 16 KiB DATA frame; the cost of a
  stream from open to end. Results go in `bench/results/`.

## Risks / Trade-offs
- **A large surface for bugs that only show against real servers.**
  Mitigation: the differential test against `h2`, the runs against
  Google's front end (task 5.2), and the fuzz targets, all
  before `add-grpc` starts.
- **Directed receive cost and TLS scatter-open feasibility.** On plain
  TCP, sized per-frame receives cost two receives for an unpadded DATA
  frame carrying data (three when `PADDED` with a zero `Pad Length`,
  four when the padding is non-empty, and one more when its data wraps
  the ring) and one or two for other frames; over TLS, `aws-lc` relies
  on streaming GCM through `aws-lc-sys` (`EVP_aes_128_gcm` /
  `EVP_aes_256_gcm`), while on `ring` and `rustls` every received TLS
  byte is copied once (the existing open copies ciphertext before
  opening in place, and straddling records copy out of the TLS staging
  buffer — a provider exception alongside `rustls`'s per-record
  allocation). Mitigation: task 2.4 is a feasibility gate run before
  group 3; it confirms streaming GCM is reachable through `aws-lc-sys`
  and measures its cost against the existing AEAD open at real record
  sizes and split points, including splits at in-record frame headers
  (and plain-TCP sized receives per frame on `io_uring` and `epoll`, for
  frames of 1 byte up to 16 KiB), for each provider against `h2`,
  recorded in `bench/results/`. Stated fallback if the gate fails:
  bounded copy of straddling bytes on every provider, with principle 3
  noted as not fully holding over TLS.
- **Per-stream receive memory.** Receive memory per connection is
  `streams_max × stream_window` (with `stream_window >= message_max` and
  `stream_window >= 65,535`) plus the per-connection receive buffer (at
  least a full record's plaintext) plus (over TLS) the TLS ciphertext
  staging buffer (at least one maximum TLS record). Callers trade that
  memory cost by planning fewer streams per connection and more
  connections.
- **Indexing `authorization`.** This is a deliberate reading of RFC 7541
  §7.1.3, documented in `docs/h2.md`, and overridable per field.
- **One send in flight per connection** may limit a connection carrying
  many busy streams. Mitigation: more connections per endpoint in the
  plan. Gathered sends are measured in task 5.1.
- **The project's position on HTTP/2 changes.** `openspec/project.md` is
  updated in task 6.2 to say that HTTP/2 exists for gRPC, and that S3
  and the XML API stay on HTTP/1.1, so the old reason still stands where
  it applied.

## Migration Plan
The change is additive. `longshore_tls` gains ALPN builders (defaulting
to offering nothing) and scatter open, so the HTTP/1.1 client and the
cache are unchanged. No published crate's API changes.

## Open Questions
- Is AWS-LC's streaming GCM (`EVP_aes_128_gcm` / `EVP_aes_256_gcm`)
  reachable through `aws-lc-sys` with acceptable cost against the
  existing AEAD open at real record sizes and split points (including
  splits at in-record frame headers), and what is the cost of sized
  receives per frame on plain TCP (`io_uring` and `epoll`, for frames of
  1 byte up to 16 KiB) and of scatter open on each provider (`aws-lc`,
  `ring`, `rustls`), compared against `h2`? Task 2.4 is a feasibility
  gate before group 3 that answers this and records the results in
  `bench/results/`. If the gate fails, the fallback is a bounded copy of
  straddling bytes on every provider, with principle 3 noted as not
  fully holding over TLS.
- Does `Io` need a vectored send for a batch of frame headers and
  payload segments to go in one submission, or are consecutive sends on
  `SendZc` enough? Task 5.1 decides by measurement.
- Whether `hpack-test-case`'s licence allows vendoring. If it does not,
  Appendix C and the Hegel round trips stand alone.
