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
`Io`, plain or TLS); the HTTP/1.1 client's pool (`longshore_http_client`),
whose planning, timers and retirement are the model for this one;
`longshore_tls`, which handshakes through rustls with no ALPN and seals
and opens records with one of three providers (`aws-lc` by default,
`ring` and `rustls` opt-in); `statechart!`; the explorer and its
`--cfg longshore_mutant` bugs; and `alloc_guard`.

## Goals / Non-Goals
- Goals:
  - an HTTP/2 client that a gRPC layer can be built on without changing
    it
  - every first principle held, with no exception, in every
    configuration `longshore_h2` supports: cleartext on any build, and
    TLS on the default `aws-lc` provider
  - RFC 9113 and RFC 7541 followed wherever they say MUST, and the
    places where this client is stricter written down
  - bounded memory and CPU against any server
  - checked against real servers (Google's front end, over its XML
    and gRPC endpoints) before `add-grpc` starts
- Non-Goals:
  - HTTP/2 over TLS with the `ring` or `rustls` providers (see *TLS*)
  - an HTTP/2 server for users; the server here is a test fixture, in a
    module documented as one, like `longshore_http_client::server`
  - HTTP/2 for S3 or for Google Cloud Storage's XML API
  - server push
  - PRIORITY and RFC 9218 priorities
  - the `Upgrade: h2c` dance
  - extended CONNECT
  - TLS 1.3 KeyUpdate, which belongs to `longshore_tls` as a change of
    its own (see *TLS*)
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
  behind its `tls` feature, which needs the `aws-lc` provider. It is
  `publish = false` and not re-exported by the facade until `add-grpc`
  ships on it.
- Decision: `H2Config::plan` sizes everything at build:
  - endpoints and connections per endpoint
  - streams per connection (`streams_max`), and a fixed ring of recently
    reset stream ids (`reset_ids_max`, see *Closed streams*)
  - the encoder and decoder table sizes
  - the largest head accepted (`head_max`, in HPACK's bytes per field:
    name + value + 32), and the decoder's field buffer of
    `max(decoder table size, head_max)` bytes (see *HPACK*)
  - the `MAX_FRAME_SIZE` the client advertises
  - the per-connection receive buffer, and over TLS the ciphertext
    staging buffer (one maximum TLS record)
  - the largest message a caller holds lent whole (`message_max`), the
    stream and connection windows (`stream_window`,
    `connection_window`), and each stream's receive ring, sized to
    `stream_window`
  - the send area for frame headers and header blocks
  - the record count at which a TLS connection retires
    (`tls_records_retire`)
  - the bounds of the section on bounds against a hostile server below
- Decision: a plan is refused, with a typed error naming the setting,
  when it breaks an invariant of *Flow control* or a limit of the RFC:
  - `stream_window` or `connection_window` above `2^31 - 1`, or
    `streams_max × stream_window` overflowing
  - an advertised `MAX_FRAME_SIZE` outside `[2^14, 2^24 - 1]`
  - `stream_window` or `connection_window` that is not a whole multiple
    of the advertised `MAX_FRAME_SIZE`, or `stream_window` below twice
    it
  - `streams_max`, connections per endpoint or `reset_ids_max` of zero
  - a TLS endpoint whose setup uses a provider other than `aws-lc`
    (the error names `aws-lc`)
  - `tls_records_retire` above `KEY_RECORDS_MAX - 2`
- Decision: `H2` is driven like `Net` and `Files`. The owner routes `Io`
  completions to it and calls `tick` with its clock, and it reports
  outcomes from `poll`. Calls take a caller token:
  - `open(endpoint, head, end_stream) -> Result<StreamRef, Refusal>`
  - `send(stream, segments, end_stream)` and `send_trailers(stream, head)`
  - `reset(stream, code)`
  - `give_back(stream, len)`: the oldest `len` lent bytes of the stream
    are returned, in the order they were lent

  Events are `Head`, `Data(segments)`, `Trailers`, `End { request_cut }`,
  `Reset { code, by }` and `NotProcessed` (the server never processed
  the stream). Each stream has a small fixed set of event slots, which
  cannot overflow. A stream's data is contiguous in its receive ring, so
  new data that arrives while a `Data` event is still waiting to be
  polled extends that event instead of taking a new slot, and the rest
  happen at most once per stream (`Head`, `Trailers`, and one of `End`,
  `Reset` or `NotProcessed`; 1xx heads are skipped). A stream that is
  reset while a `Data` event waits drops that event and reclaims its
  bytes at once, so a reset stream never holds its ring. The connection
  never has to stop reading because a caller is slow to poll.
- A response followed by `RST_STREAM(NO_ERROR)` is kept. A server that
  has sent its whole response (END_STREAM) may send
  `RST_STREAM(NO_ERROR)` to stop the request body, and RFC 9113 §8.1
  says a client MUST NOT discard the response for it. gRPC servers do
  this whenever they finish before the client's stream ends (grpc-go
  sends it right after trailers), and a `BidiWriteObject` that fails
  part way or that the server finalizes early has exactly that shape.
  Such a reset delivers everything queued, and the stream ends with
  `End { request_cut: true }`: it sends nothing more, the caller's send
  buffers are given back, and the caller learns its request body was
  cut short. A reset with any other code, or before the server's
  END_STREAM, drops a waiting `Data` event as above.
- Why give-back is in order: the ring is reclaimed only from its oldest
  lent byte, so a byte given back out of order frees nothing until the
  bytes before it come back. Taking returns in order keeps each stream's
  lending state to two cursors, with no table to size and nothing that
  can fill. A caller that completes messages out of order (the gRPC
  layer, holding several messages of one stream) keeps its own record
  of completed messages and gives bytes back once the oldest is done.
  That record is per message, not per frame, and belongs to `add-grpc`.
  - Alternative considered: a cap on segments lent per stream, past
    which `Data` events wait. A server that splits one `message_max`
    message into more frames than the cap would deadlock a caller
    holding that message for its end.
  - Alternative considered: giving back in any order, with a planned
    table of returned ranges. It works, but it adds a table, a
    fallible `give_back`, and a state the explorer must cover, for no
    reclaimed byte.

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
  - PRIORITY frames on a nonzero stream id are accepted and ignored
    (PRIORITY on stream 0 is a connection error `PROTOCOL_ERROR`, as
    RFC 9113 §6.3 requires).
  - PUSH_PROMISE is a connection error (`PROTOCOL_ERROR`) whenever it
    arrives. RFC 9113 §8.4 makes it an error only once `ENABLE_PUSH = 0`
    is acknowledged, but a server can promise only on a stream the
    client opened, and our SETTINGS precede our first HEADERS on the
    connection's ordered bytes. A compliant server has therefore applied
    `ENABLE_PUSH = 0` before it could push, and nothing is lost by
    treating every PUSH_PROMISE as an error.
  - A stream id is idle when it is even and nonzero (stream 0 is the
    connection, not a stream; push is off, so the server can neither
    open nor reserve any nonzero even id) or odd and above the highest
    the client has opened. Any frame but PRIORITY on an idle id is a
    connection error (`PROTOCOL_ERROR`), as RFC 9113 §5.1 requires.
    PRIORITY on an idle id is accepted and ignored, as §5.1 and §6.3
    allow, and counts toward `small_frames_max` like any PRIORITY.
  - Frames for closed streams follow *Closed streams* below.
- Non-DATA frames are parsed incrementally through the connection
  buffer, so it need not hold a whole frame: header blocks stream into
  the HPACK decoder, SETTINGS are read 6 bytes per entry, GOAWAY keeps
  its first 128 bytes of debug data and discards the rest, and unknown
  frames are discarded in pieces. The connection buffer is sized by the
  plan (over TLS, at least one record's plaintext, since a record's
  non-DATA bytes land there), and the advertised `MAX_FRAME_SIZE` can be
  larger than it.
- Responses are checked:
  - exactly one `:status`, and no other pseudo-header
  - field names of lowercase `tchar`s only, with `:` only to begin a
    pseudo-header; field values with no NUL, CR or LF and no leading or
    trailing space or tab (RFC 9113 §8.2.1)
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
  - The stream chart is RFC 9113 §5.1's table: small, closed, and
    costly when wrong. That makes it a natural early candidate for the
    proposed `add-core-generation` (states and transitions proved in
    Lean, dispatch generated). If that change lands first, the stream
    chart is written there and the connection's life stays on
    `statechart!`. Either way the stream chart's guards and actions
    touch no buffers and no `Io`, so the chart can move later.

### Closed streams
RFC 9113 §5.1 treats a frame on a closed stream by how the stream
closed, so the client keeps what it needs to tell:

- **Closed by the server** (END_STREAM received with our side also done,
  or RST_STREAM received), while the stream still holds its slot: a
  further DATA or HEADERS is a connection error (`STREAM_CLOSED`), as
  §5.1 requires. WINDOW_UPDATE and RST_STREAM are accepted, as §5.1
  allows them briefly after our own END_STREAM.
- **Reset by the client**: frames the server sent before it saw our
  RST_STREAM are still arriving, and §5.1 asks that they be tolerated.
  When the client sends RST_STREAM, the stream's id enters the
  `reset_ids_max` ring with the bytes the client sent that the server
  has not yet credited. While the stream holds its slot or its id is in
  the ring:
  - DATA is discarded through the connection buffer and credited back to
    the connection window
  - HEADERS and CONTINUATION are decoded and dropped, because RFC 9113
    §4.3 requires every field block to be decoded so the dynamic table
    stays in step
  - WINDOW_UPDATE credits the ring entry's remaining bytes
- **Forgotten**: an odd id at or below the highest opened that is in
  neither a slot nor the ring. The client cannot tell how it closed, so it
  tolerates it the way it tolerates a reset stream (HEADERS decoded and
  dropped, DATA credited to the connection window), and every such frame
  counts toward `small_frames_max`. RFC 9113 §5.1 allows treating these
  as `STREAM_CLOSED` after a reasonable time; tolerating and counting
  them keeps a burst of cancellations from ending a healthy connection
  while a server still cannot send them without limit.

The ring holds at least `streams_max` entries (default `max(64,
streams_max)`), so cancelling every stream of a connection at once keeps
every one of them remembered.

### HPACK
- The decoder is streaming. It decodes a header block as its HEADERS and
  CONTINUATION frames arrive. It keeps the dynamic table, plus one
  field buffer of `max(decoder table size, head_max)` bytes, sized by
  the plan, for the field it is part way through. Its memory is
  therefore bounded by the table size and `head_max`, whatever the
  block's length.
  - Why that size: a literal with incremental indexing must be inserted
    even when its head is past `head_max` (below), so the buffer must
    hold any field that fits the table, and any field that fits
    `head_max` must be kept to be delivered. A field larger than both
    is checked as it streams and discarded, and its insertion, if any,
    empties the table, as RFC 7541 §4.4 says.
  - A field is decoded into the buffer, never straight into the table's
    ring, and it is inserted from the buffer once whole. A literal
    whose name is indexed copies that name into the buffer before
    anything is evicted, so an insertion that evicts the very entry it
    names (RFC 7541 §4.4) still has its name.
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
- Received DATA payloads are never copied. Frame headers, header blocks,
  control frames, a `PADDED` DATA frame's `Pad Length` byte and its
  trailing padding land in the per-connection receive buffer. Each
  stream has its own receive ring, sized to `stream_window`, and a DATA
  frame's data bytes (`frame length - 1 - Pad Length` when `PADDED`)
  land straight in it, as the HTTP/1.1 client receives bodies straight
  into the caller's buffer:
  - On plain TCP, by receives sized so that no data byte lands in the
    connection buffer and no byte of the next frame lands in a ring (see
    *Receiving on plain TCP*).
  - Over TLS, by opening each record progressively into the
    destinations its plaintext belongs to (see *TLS*).
- Segments lent to the caller are ranges `(BufId, offset, len)` of the
  stream's own receive ring (a payload crossing the end of the ring is
  lent as two ranges). They are given back in the order they were lent,
  and each return reclaims ring space at once. A stream's window is
  credited by reclaimed bytes and by discarded padding. The connection's
  window is credited by bytes reclaimed from stream rings and by bytes
  discarded (padding, and DATA for closed streams). No window is ever
  advertised past the writable free space of its stream's ring. A
  stream's slot and ring are not reused until the stream is closed and
  all of its lent bytes have been given back.
- Credits go out in WINDOW_UPDATE frames, in whole frames. For a
  stream with `reclaimed` bytes not yet credited and `remaining` window,
  an update is sent when any of these holds:
  - `reclaimed >= stream_window / 2`
  - `remaining < message_max`, `remaining + reclaimed >= message_max`,
    and `reclaimed >= MAX_FRAME_SIZE`, so a stream holding a whole
    message gets room for the next one without an update per frame
  - `remaining < MAX_FRAME_SIZE` and
    `remaining + reclaimed >= MAX_FRAME_SIZE`, so a server that waits
    for room for a whole frame is never left waiting on credit it is
    owed
  - `remaining == 0` and `reclaimed > 0`, so a stream never waits on
    credit it is owed

  An update credits as much of `reclaimed` as leaves the window
  (`remaining` plus the credit) a whole multiple of the advertised
  `MAX_FRAME_SIZE`, and the rest waits for the next update. The one
  exception is a spent window with less than one frame reclaimed, which
  is credited all it is owed. The connection window follows the same
  rule with its own sizes. The default `stream_window` is the largest of
  `65,535` (the RFC 9113 default), `2 × MAX_FRAME_SIZE`, and
  `2 × message_max`, rounded up to a whole multiple of `MAX_FRAME_SIZE`
  (65,536 at the default 16 KiB frame size when `message_max` is small),
  so a stream satisfies every plan floor and can receive the next
  message while its caller holds the last one.
- Why the third trigger: RFC 9113 lets a server either fill a residual
  window with a short frame or wait for room for a whole one. Take a
  server that ends a message with a short frame, which leaves
  `remaining` at part of a frame, and then waits, while the caller
  holds that message until its end. Without the third trigger, nothing
  need fire when `stream_window` is below `2 × message_max`: `reclaimed`
  can be under half a window, `remaining + reclaimed` under
  `message_max`, and `remaining` is not zero. Because the plan keeps
  `stream_window` at least `message_max + MAX_FRAME_SIZE`, a caller
  holding one message and having given back the rest leaves
  `remaining + reclaimed >= MAX_FRAME_SIZE`, so the third trigger fires
  and the credit leaves at least one whole frame of window. A server
  that fills residual windows, as Google's front end does, keeps seeing
  whole-frame windows, since its `remaining` reaches zero rather than
  stopping part way through a frame. The test server has a mode that
  sends only whole frames, so the exploration's progress property
  covers this case.
- Why whole frames: a server fills whatever window it is given.
  Against Google's front end, a 64 KiB window credited 32,767 bytes at
  a time drew DATA frames of 1, 1, 2, 2, 3, 3, ... bytes, one per
  credit and a third of all frames (*Evidence from real servers*). When
  every window is a multiple of the frame size, a server sending full
  frames has no remainder to fill, and the short frames left are the
  ones its upstream hands it.
- A slow consumer fills only its own stream's ring and stalls only its
  own stream once its window is spent. PING, control frames and other
  streams keep working through the connection buffer and their own
  rings.
- Invariants that `H2Config::plan` checks:
  - **Connection window:** `connection_window >= streams_max × stream_window`,
    so slow consumers holding their full stream windows cannot exhaust
    the shared connection window and starve another stream. With
    `connection_window <= 2^31 - 1` this caps `streams_max` at 511 for
    4 MiB stream windows.
  - **Stream window:** `stream_window >= message_max + MAX_FRAME_SIZE`,
    where `message_max` is the largest message a caller holds lent
    whole before giving back (set by the gRPC layer: about 2 MiB plus
    framing for Google Cloud Storage), so a stream cannot deadlock
    waiting for the rest of a message while the server waits for
    window, even a server that sends only whole frames (see the third
    trigger above).
  - **RFC default floor:** `stream_window >= 65,535` (the RFC 9113
    §6.9.2 default initial window), because the server may send up to
    65,535 bytes on a stream before it acknowledges our SETTINGS; with
    `connection_window >= streams_max × stream_window` this also keeps
    the connection window at or above the RFC default.
  - **Whole frames:** `stream_window` and `connection_window` are whole
    multiples of the advertised `MAX_FRAME_SIZE`, and `stream_window`
    is at least twice it, so a half-window credit is at least one whole
    frame. The startup WINDOW_UPDATE raises the connection window from
    the RFC's 65,535 to exactly `connection_window`.
  - **Reset-id ring:** `reset_ids_max >= streams_max`.
- Memory and pinning: `Limits` has one size per buffer class, shared by
  every user of that backend (`crates/longshore_common/src/io/limits.rs`).
  Putting the stream rings in the large class would make every large
  buffer on that `Io` `stream_window` bytes: the caller's upload
  buffers, and those of any `Net`, `Files` or HTTP/1.1 client sharing
  the ring. A process running gRPC to Google Cloud Storage beside the S3
  client or `Files` on one ring is the expected case. So:
  - The stream rings are a class of their own, `stream_rings` (a count
    and a size), which `Limits` gains in this change. It is laid out
    after the other classes and registered like them, and only
    `longshore_h2` uses it.
  - `H2Config::plan` composes into the owner's `Limits` the way
    `longshore_tcp` adds its area: it adds its stream rings to the
    `stream_rings` class, whose size is the largest `stream_window` of
    the plans sharing that `Io`, and it adds its connection buffers,
    send areas and TLS staging buffers to the small class, raising that
    class's size to what they need (one TLS record and its overhead,
    about 17 KiB) if no other user needs more. The large and aligned
    classes keep the sizes their own users set.
  - `UringIo` registers every pool buffer, so the total must fit under
    `RLIMIT_MEMLOCK`; registration past it fails with an error that
    names the limit.

  Worked sizing for Google Cloud Storage: `message_max` about 2 MiB, so
  `stream_window` 4 MiB; 8 connections × 8 streams × 4 MiB = 256 MiB of
  stream rings, about 1.6 MiB of small buffers for the connections and
  TLS, and the caller's other buffers at their own sizes (for example
  128 MiB of 1 MiB upload buffers), about 386 MiB pinned in all.
  `docs/h2.md` gives the formula and this example.
  - Alternatives considered: the large class, which makes every large
    buffer on the ring 4 MiB; the aligned class, which `Files` uses for
    direct I/O with a size of its own, so the same conflict.
- Alternatives considered:
  - Lend segments from a shared receive buffer ring. Partially filled
    receives (one MSS or one TLS record per completion) pin whole ring
    buffers and can exhaust the ring well below `stream_window`: one
    slow stream receiving 100 bytes in each of many 16 KiB buffers pins
    a hundred times its window, forcing over-provisioning, copying, or
    resetting healthy streams.
  - Copy payloads out of a shared receive buffer into per-stream
    areas. This breaks principle 3.
  - Stop reading the socket when one consumer is slow. This stalls
    every stream, PING included, behind one slow consumer.
- Sending: frame headers and header blocks are written into the
  connection's send area. DATA payloads are sent from the caller's
  registered buffers. On plain TCP, a batch's frame headers and payloads
  go out as consecutive sends or one gathered send (task 5.1 measures
  which). Over TLS, a record is sealed by gathering its parts (control
  frames and header blocks from the send area, a DATA frame's 9-byte
  header, and the payload from the caller's buffer) into one record (see
  *TLS*), so no payload is copied and no frame needs a record of its
  own. A caller's buffer stays lent until the completion that covers its
  last byte. One send is in flight per connection, as with `Stream`
  today. Each send carries a batch:
  1. control frames first (SETTINGS ACK, PING ACK, RST_STREAM,
     WINDOW_UPDATE)
  2. then HEADERS
  3. then DATA, taken from the streams that have window, in turn, one
     frame each
- Window arithmetic is checked: an increment of 0 is `PROTOCOL_ERROR`,
  and a window past `2^31 - 1` is `FLOW_CONTROL_ERROR`, at the stream or
  connection level as §6.9 places them.

### Receiving on plain TCP
- The baseline is sized receives: 9 bytes for a frame header; the
  payload of a non-DATA frame (or the next piece of it); 1 byte for a
  `Pad Length`; then the data bytes into the stream's ring (two
  receives when they wrap the ring's end); then any trailing padding
  into the connection buffer. A DATA frame costs two receives, three or
  four when `PADDED`, one more when it wraps; other frames cost one or
  two. The repository's own measurement of this shape
  (`bench/results/m35-tcp-small-frames-kernel-share-dgx-spark.md`, the
  direct mode: a receive for each header and each body) ran at about
  2.0 million frames a second against 11.4 million for a ring of
  buffers, so the cost per frame is real for small frames.
- The candidate improvement is a vectored receive, `Op::RecvSpans`
  (`readv` on `PosixIo`, `IORING_OP_READV` on `UringIo`, and the same in
  `SimIo`), built on the span lists `Op::FileWriteSpans` already uses.
  Once a DATA frame's header (and `Pad Length`) is parsed, one receive
  names the data's ring range (two when it wraps), the padding to
  discard, and the next frame's 9-byte header in the connection buffer.
  A non-DATA frame's payload and the next 9-byte header are one receive
  into the connection buffer. A short read is resumed where it stopped.
  Back-to-back frames then cost one receive each, still with no copy and
  no byte of one frame landing where another's belongs.
- Armed receives (`Op::ArmedRecv`, `Op::ArmedRecvZc`) are not used for
  HTTP/2: they deliver into shared backend buffers, and lending from
  those across ticks pins them as in the first alternative above, while
  copying out of them breaks principle 3.
- Task 2.1 measures both and decides whether `Op::RecvSpans` is built in
  this change (see *Feasibility gate*).
- The small-frame bound (see the bounds below) keeps a server from
  multiplying the per-frame cost with frames that do no work.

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
    below, so tick frequency stays the owner's choice
- A GOAWAY from the server marks its connection as draining. No new
  stream opens on it. Streams above its last stream id are reported
  `NotProcessed`, and the ones at or below it run to their end. A later
  GOAWAY can only lower the last id.
- `ENHANCE_YOUR_CALM` with `too_many_pings` doubles that endpoint's
  `idle_ping` for the next connection, up to the planned `idle_ping_max`
  (default `10 × idle_ping`). Once a connection to that endpoint has
  stayed up for `idle_ping_reset_after` (default `2 × idle_ping_max`)
  without the signal, `idle_ping` returns to its planned value, so
  dead connections are never left unnoticed for long.
- `REFUSED_STREAM` is reported `NotProcessed` too. Every other reset or
  loss is reported as such, and `longshore_h2` sends nothing again on its
  own: whether a request may be repeated is the caller's to decide.
- Retiring a connection: GOAWAY with the highest stream id processed
  (none, for a client, so 0), and close once its streams end.
- TLS record limit: `longshore_tls` refuses to seal or open past
  `KEY_RECORDS_MAX` (2^24) records under one key, and has no KeyUpdate.
  When either direction's count reaches `tls_records_retire` (default
  `KEY_RECORDS_RETIRE`, 2^23), the connection drains: no new stream
  opens on it, it sends GOAWAY (0, `NO_ERROR`), and its open streams run
  on. Two sent records are held back below `KEY_RECORDS_MAX`, so a final
  GOAWAY and `close_notify` can always be sealed. A stream still open
  when a direction reaches its hard limit is reported
  `Reset { by: TlsRecordLimit }`, distinct from a transport loss or
  `NotProcessed`, so `add-gcs-grpc` knows to resume it on a new
  connection with its read or write handle. At full 16 KiB records,
  `tls_records_retire` comes after about 137 GB received. Google's front
  end sends each frame header in a record of its own, and the 767 MB
  reads in *Evidence from real servers* took 70,826 to 88,198 records,
  8.7 to 10.8 KB a record, so against it retirement comes after about
  73 to 91 GB, and the hard limit after twice that. A `BidiReadObject`
  of a large object reaches retirement, and one long enough reaches the
  hard limit: that is the case `TlsRecordLimit` exists for, and
  `add-gcs-grpc` resumes it.
  - Why not KeyUpdate here: rustls's extracted secrets carry the
    derived keys, not the traffic secret KeyUpdate needs, and the
    post-handshake messages and their state machines are a
    `longshore_tls` change of their own. The keying in *TLS* allocates
    nothing, so KeyUpdate can be added without touching principle 2.
  - Risk this leaves: `longshore_stream` ignores handshake records after
    the handshake, so a server-initiated KeyUpdate would make the next
    record fail authentication. This affects the HTTP/1.1 client today
    and is tracked in #91. Task 5.2 watches long transfers against
    Google's front end for one. If one is seen, #91 comes before
    `add-gcs-grpc`.

### Bounds against a hostile server
Each bound is counted in the connection's diagnostics, and a breach ends
the connection with GOAWAY and the code shown. Each limit is a setting
with a default. Every rate limit is measured per planned interval on the
client's clock, not per `tick`, since tick frequency is the owner's
choice.

Receiving frame by frame means the CPU a connection costs grows with the
number of frames, not the number of bytes. A server could send 1-byte
DATA frames, `PADDED` DATA with no data, PRIORITY frames, empty frames
of an unknown type, repeated 1xx heads, unsolicited ACKs, repeated
GOAWAYs, or 1-byte WINDOW_UPDATEs, and stay inside every window and
every per-type limit. So the small-frame bound (`small_frames_max`)
counts **every** received frame except these exemptions, each of which
answers something the client did or carries real data:

- a DATA frame with at least `data_frame_small` data bytes (padding not
  counted), on a stream that holds its slot or a reset stream whose id
  is in the ring (in-flight data after our RST_STREAM is full-sized and
  not counted)
- a WINDOW_UPDATE that only restores credit for bytes the client sent
  and that has not yet been credited, and that either credits at least
  `window_update_small` bytes or restores the whole uncredited amount:
  - on stream 0 or a stream holding its slot, in any state, keeping the
    window at or below its high-water mark. Each send window's
    high-water mark starts at 65,535 on stream 0 and at the server's
    `INITIAL_WINDOW_SIZE` on a stream, shifts with any change to
    `INITIAL_WINDOW_SIZE`, and moves up to the new window size when a
    counted WINDOW_UPDATE raises the window above it. A server's
    one-time raise at startup therefore counts once, and later credits
    up to that mark are exempt.
  - on a reset stream whose id is in the ring, up to the entry's
    remaining uncredited bytes
- an ACK matching the client's own outstanding PING or SETTINGS
- a stream's final (non-1xx) response head and its trailers, with the
  CONTINUATION frames that complete them (already bounded by
  `block_max`)

The bound's allowance grows with the data received. In each interval a
connection may receive `small_frames_max` counted frames, plus one for
every `small_frame_bytes` of DATA data bytes (padding not counted) it
received in that interval on streams holding their slots or on reset
streams in the ring. Real servers send short DATA frames whenever their
upstream hands them a short piece: Google's front end, serving the XML
API at about 35 MB/s, sent up to 144 DATA frames under 1 KiB in one
second (one per 383.6 KiB over the 767 MB read) and up to 425 under
16 KiB in one second (one per 108.6 KiB over the read); over gRPC
ReadObject it sent at most 12 under 1 KiB in a second (*Evidence from
real servers*). A fixed count per interval that fits one link speed
would cut off a faster link. An allowance per byte keeps the work per
byte bounded at any speed, since a flood of tiny frames earns allowance
only by carrying real data. At ~35 MB/s the default `small_frame_bytes`
of 64 KiB earns about 534 per second, so its margin over the measured
peak depends on `data_frame_small` (set by task 5.2): about 3.7× the
144/s peak under 1 KiB, and about 1.26× the 425/s peak under 16 KiB; a
`data_frame_small` near 1 KiB keeps several times the peak.

Everything else counts: small DATA, frames on forgotten closed streams,
WINDOW_UPDATEs that raise a window above its high-water mark or credit
less than `window_update_small` without settling the debt, unsolicited
ACKs, PRIORITY, unknown types, GOAWAY, server-initiated PING and
SETTINGS (which also have their own limits), and 1xx heads.

Over TLS the work also grows with the number of records: each costs a
`begin_open`, a tag check and a pass through the provisional parser. A
server could send a full 16 KiB DATA frame, which is exempt, as 16,384
one-byte records, and `tls_records_retire` alone would let 2^23 of them
through before the connection drains. So short records are bounded too.
A record is short when it carries less than `record_small` bytes of
plaintext — a threshold of its own, separate from `data_frame_small`,
defaulting below the 1,378-byte plaintext of Google's front end's
~1,395-byte ramp records (for example 1 KiB). The evidence shows two
legitimate record-splitting patterns from Google's front end: each
9-byte frame header in a 26-byte record of its own (about one short
record per frame), and dynamic record sizing, which sends the first
~1 MB of a connection and traffic resuming after an idle stall in
~1,395-byte records (1,378 bytes of plaintext, about 12 records per
16 KiB DATA frame). Keeping `record_small` below their 1,378-byte
plaintext keeps dynamic record sizing out of the short-record count
regardless of `data_frame_small`. In each interval,
the short records received may exceed the frames received by at most
`small_records_max`, plus one per `small_frame_bytes` of DATA data
bytes received, the same growth rule as the small-frame bound. A frame
split across many tiny records is then bounded by the data it carries,
and a frame per record is already bounded by the frame count. Task 5.2
calibrates `record_small` and `small_records_max` with the other
defaults so a full record-size ramp at connection start and after an
idle stall stays within the allowance.

An upload's flow-control credits cannot trip the bound. Bursts of many
small unary calls (each a DATA frame under `data_frame_small`) and of
cancellations do count, so task 5.2 calibrates `data_frame_small`,
`window_update_small`, `small_frames_max`, `record_small`,
`small_records_max` and `small_frame_bytes` against downloads (including
dynamic record-size ramps), bursts of small unary calls, and
cancellations.

| What | Limit | Code |
|---|---|---|
| CONTINUATION frames and bytes in one header block | `block_max` | `ENHANCE_YOUR_CALM` |
| PING frames not yet answered | `ping_acks_max` | `ENHANCE_YOUR_CALM` |
| SETTINGS frames per interval | `settings_max` | `ENHANCE_YOUR_CALM` |
| RST_STREAM frames per interval | `resets_max` | `ENHANCE_YOUR_CALM` |
| Empty DATA frames without END_STREAM, per stream | `empty_data_max` | `ENHANCE_YOUR_CALM` |
| Received frames per interval, less the exemptions above | `small_frames_max`, plus one per `small_frame_bytes` of data received | `ENHANCE_YOUR_CALM` |
| Short TLS records (plaintext under `record_small`) per interval, beyond one per frame received | `small_records_max`, plus one per `small_frame_bytes` of data received | `ENHANCE_YOUR_CALM` |
| A table size update above what was advertised | — | `COMPRESSION_ERROR` |
| A frame above our `MAX_FRAME_SIZE` | — | `FRAME_SIZE_ERROR` |

### TLS
HTTP/2 over TLS needs the `aws-lc` provider. On it, every first
principle holds with no exception: received payloads are opened straight
into their stream's ring, payloads are sealed straight from the caller's
buffer, and nothing allocates once the connection is set up.

- **ALPN.** `ClientSetup` gains `with_alpn(&[&[u8]])` (rustls'
  `alpn_protocols`), and the handshake reports the protocol selected.
  When `h2` is required and not selected, `H2` closes the connection
  and reports `Refusal::NoAlpn`. Rustls rejects a server that selects a
  protocol the client never offered. `ServerSetup` gains the same, for
  the test server. The HTTP/1.1 client offers nothing and is unchanged.
  ALPN works with every provider, since the handshake is rustls's.
- **Why the record has to be opened in parts.** A TLS record does not
  line up with frames: a 16 KiB record carries a DATA frame's 9-byte
  header and its first 16,375 bytes, and a server may put frames of
  several streams in one record. (Google's front end, for one, puts
  each frame header in a record of its own and a full 16 KiB payload
  alone in the next.) Which stream a byte belongs to is known
  only once the bytes before it are decrypted. So a record is opened
  progressively, choosing each next destination from the plaintext
  already opened.
- **Keying without allocation.** AWS-LC's streaming GCM goes through the
  EVP cipher interface (`EVP_aes_128_gcm`, `EVP_aes_256_gcm`), whose
  `EVP_CipherInit_ex` allocates its context only when it is given a
  cipher. So each direction holds two `EVP_CIPHER_CTX`s, one per suite,
  initialised with their cipher when the connection's buffers are set
  up (before the heap is sealed). Keys, suite changes and each record's
  nonce are then set with a null cipher, which allocates nothing.
  `aes_gcm_cleanup` does not wipe the key schedule, so clearing a
  direction rekeys both contexts with a zero key and resets them
  (`EVP_CTRL_INIT`) instead of freeing them; they are freed when the
  direction drops. Both contexts run the same GCM kernels as the
  existing `EVP_AEAD_CTX` open (8-way on AArch64, AVX-512 or AES-NI on
  x86-64).
- **A record opener.** `longshore_tls` gains a pull-driven
  `RecordOpener`, borrowing only the direction:
  1. `begin_open(header, ciphertext_len)` checks the header, the length
     and the record count, sets the nonce and feeds the 5-byte header as
     additional data.
  2. `decrypt_chunk(ciphertext, destination)` runs one
     `EVP_DecryptUpdate` into a destination the caller chose, and
     returns how many bytes it wrote. The caller borrows the ciphertext
     and the destination from `Io` for that one call, looks at the
     plaintext so far, and picks the next destination.
  3. `finish(tag)` verifies the tag (`EVP_DecryptFinal_ex`) and returns
     the record's content type and real length, with the TLS 1.3 inner
     type byte and padding stripped, even when the padding spans two
     destinations: the opener tracks the last non-zero byte and where it
     fell. It also keeps a record's first two bytes, so an alert record
     opened into a stream's ring still yields its description.

  `longshore_tls` knows nothing of HTTP/2. A callback that chose
  destinations from inside the opener would need to borrow `Io` for the
  destination while the opener held a borrow of it for the ciphertext,
  which the borrow checker refuses.
- **How `longshore_h2` drives the opener.** Destinations are chosen
  assuming no TLS padding, and never past a destination's writable free
  space or over lent bytes. A frame header or `Pad Length` byte opened
  inside a record is parsed provisionally, only to choose where the
  following bytes go: a DATA frame's data bytes to its stream's ring,
  everything else to the connection buffer. A header that fails to
  parse, or names a closed stream or one without room, sends the rest
  of the record to the connection buffer. No protocol action (errors,
  state changes, window or lending accounting) happens until `finish`
  verifies the tag. A failed tag discards every write and ends the
  connection with a fatal TLS error. Tampered bytes can only steer where
  decrypted bytes land within writable free space, and nothing acts on
  them before the tag is checked. A record whose content is all data
  bytes of one frame, in one destination with room, opens in one chunk,
  the same work as the existing open.
- **Sealing in parts.** `Direction::seal_gather(content_type, parts,
  destination)` seals one record from several slices with the same
  contexts: one `EVP_EncryptUpdate` per part, then the content type,
  `EVP_EncryptFinal_ex` and the tag. `Stream` gains a gathered send that
  names its parts as pool spans. A batch's control frames, header
  blocks, a DATA frame's 9-byte header and its payload from the caller's
  registered buffer go into one record, with no copy of the payload.
- **Why not `ring` or `rustls`.** Both open only a whole record in one
  contiguous buffer. Every way around that breaks a principle: opening
  in a staging buffer and copying out copies every byte (principle 3);
  opening in a shared buffer and lending from it lets one slow stream
  pin buffers far past its window (the first alternative under *Flow
  control*); and falling back to HTTP/1.1 cannot carry gRPC. So
  `longshore_h2` supports TLS only on `aws-lc`, and a plan with a TLS
  endpoint on another provider is refused. `ring` and `rustls` stay what
  they are for HTTP/1.1, and cleartext HTTP/2 works with any build.
  - Alternative considered: support them with a single copy, and amend
    principles 2 and 3 in `openspec/project.md` to name the exception.
    It would keep provider parity for HTTP/2, at the cost of two slow
    paths, their tests, and a written exception in the principles.
- **Feasibility gate.** Task 2.1 runs two spikes before the connection
  is built, and records them in `bench/results/`:
  - **A, AWS-LC streaming GCM.** Allocation count, with `alloc_guard`
    and AWS-LC's `CRYPTO_set_mem_functions` hooked in a test binary of
    its own, across keying, a suite change, clearing and rekeying, ten
    thousand opens in parts and ten thousand gathered seals; and
    throughput and CPU per GiB on 16 KiB records, on AArch64 and
    x86-64, for the existing `EVP_AEAD_CTX` open, a one-chunk
    `EVP_CIPHER_CTX` open, opens split 9 B + 16,375 B and 8 KiB + 9 B +
    8 KiB, and a gathered seal of 9 B + 16,375 B. It passes when the
    steady state allocates nothing and opening and sealing in parts are
    within 10% of `EVP_AEAD_CTX`. If a one-chunk `EVP_CIPHER_CTX` open is
    within 2% of `EVP_AEAD_CTX`, HTTP/2 connections use the cipher
    contexts alone. If it fails, work stops and the result goes to the
    user: there is no fallback that copies.
  - **B, receiving on plain TCP.** Throughput and CPU per GiB on
    `UringIo` and `PosixIo` for frames of 64 B, 1 KiB, 16 KiB and
    64 KiB: sized receives, `Op::RecvSpans` (a prototype), and the `h2`
    crate. `Op::RecvSpans` is built in this change if it cuts CPU per GiB
    by at least 15% at 16 KiB or 30% at 1 KiB and below; otherwise it is
    left out, with the numbers recorded.
- Cleartext HTTP/2 uses prior knowledge (RFC 9113 §3.3), as gRPC
  expects of local servers and test fixtures. The `Upgrade` from
  HTTP/1.1 was deprecated by RFC 9113 and is not built.

### Evidence from real servers
Measured on 2026-12-09 from macOS on a home link of about 35 MB/s, with
a small probe client on OpenSSL (every server frame, inbound TLS record
lengths and post-handshake TLS messages recorded), `nghttp` from
nghttp2 1.71.0, and a check of AWS-LC's allocator. The objects were
`gs://gcp-public-data-landsat/index.csv.gz` (767 MB, public) and the
first 4 GiB of a public 17 GB object on S3. The probes are in
`bench/spikes/h2live/`, and the results, raw outputs and commands in
`bench/results/h2-live-gfe-s3-2026-12-09.md`. Task 5.2 repeats this
with the client itself.

- **Google's front end** (`storage.googleapis.com`): TLS 1.3,
  `TLS_AES_256_GCM_SHA384`, ALPN `h2`, the XML API and gRPC alike.
  Its SETTINGS are `MAX_CONCURRENT_STREAMS` 100, `INITIAL_WINDOW_SIZE`
  1 MiB and `MAX_HEADER_LIST_SIZE` 64 KiB (so frames of at most
  16,384 bytes and a 4,096-byte HPACK table), followed at once by one
  WINDOW_UPDATE of 983,041 raising stream 0 to 1 MiB: the one-time
  startup raise the high-water mark is written for. No `PADDED` DATA,
  PRIORITY, PUSH_PROMISE or GOAWAY was seen.
- **gRPC ReadObject** works over the same endpoint, anonymously on a
  public object and with a bearer token, and ends with trailers. The
  server sent one PING near the end of each ReadObject stream, also on a
  341-second read held to a 64 KiB window, and none while a stream was
  stalled on credit.
- **DATA frame sizes**, over whole 767 MB reads:

  | Read | Window offered | DATA frames | Under 1 KiB: in all, most in one second | Under 16 KiB: most in one second |
  |---|---|---|---|---|
  | XML API | 16 MiB | 48,910 | 1,954, 144 | 425 |
  | XML API | 16 MiB | 47,457 | 277, 23 | 147 |
  | XML API | 2^31 - 1 | 49,229 | 610, 77 | 367 |
  | gRPC | 4 MiB | 46,867 | 20, 12 | 79 |
  | gRPC | 4 MiB | 46,849 | 6, 6 | 52 |

  With a 64 KiB window credited in odd amounts, a third of all frames
  were 1 to a few hundred bytes, each filling a residual window. Non-DATA
  frames were at most six per connection.
- **TLS records**: inbound records never carried more than 16,384 bytes
  of plaintext. Google's front end puts each 9-byte frame header in a
  26-byte record and also uses dynamic record sizing: the first ~1 MB of
  a connection (`cal-grpc-64k-win.json`: 735 records;
  `cal-json-16m-win-1.json`: 747 records) and slow reads after idle
  stalls (`json-slow.json`: 5,883 of 6,401 records; `grpc-slow.json`:
  5,887 of 6,404 records) arrive in 1,395-byte records (1,378 bytes of
  plaintext). A 767 MB read took 70,826 to 88,198 records, and 4 GiB
  from S3 on one connection (TLS 1.3, `TLS_AES_128_GCM_SHA256`) took
  263,821, far below `tls_records_retire`'s default of 2^23.
- **KeyUpdate**: none, from Google's front end over seven 767 MB
  connections and the slow reads, or from S3 over 4 GiB on one
  connection. The only post-handshake messages were Google's two
  NewSessionTickets at the end of the handshake. #91 stays open.
- **AWS-LC** (`aws-lc-sys` 0.47.0, macOS on AArch64, allocations counted
  through `CRYPTO_set_mem_functions`), for AES-128-GCM, AES-256-GCM and
  ChaCha20-Poly1305: a cipher context costs two allocations at setup
  and none after. Opening a 16,385-byte record in chunks of 1, 7, 1,000,
  4,096 and 16,385 bytes gives the right plaintext; a bad tag is
  refused; a rekey with a null cipher and the wipe (a zero-key rekey and
  `EVP_CTRL_INIT`) work and the context is used again. None of these
  allocates. Spike A still measures x86-64, gathered seals and
  throughput.

### Testing (what each tool is for)
- **Hegel** property tests, on the codecs and the accounting:
  - HPACK: encode then decode is the identity, with any sequence of
    fields, size updates and evictions, including a literal whose
    indexed name is evicted by its own insertion (RFC 7541 §4.4), and
    the two tables are equal after every block.
  - The decoder takes any bytes within its memory bound, and ends in a
    value or an error and never a panic.
  - Huffman round trips.
  - The HPACK integer codec and frame encode and decode round trip.
  - Flow control and stream rings: any sequence of sends, receives
    (including payloads wrapping the end of a stream's ring), in-order
    give-backs, resets, settings changes and updates keeps every window
    within `[-2^31, 2^31 - 1]`, keeps `advertised = received + window`,
    credits windows only by reclaimed or discarded bytes, never
    advertises a window past the writable free space of its stream's
    ring, never lands one stream's bytes in another stream's area, and
    leaves every window a whole multiple of `MAX_FRAME_SIZE` after each
    update except a spent window credited less than one frame.
  - The small-frame count: for any sequence of frames, the frames
    counted are exactly those outside the exemptions, and the connection
    ends exactly when an interval's counted frames pass `small_frames_max`
    plus that interval's data bytes over `small_frame_bytes`. Likewise
    for short TLS records (plaintext under `record_small`) beyond one
    per frame against `small_records_max`, for any split of the same
    frames into records.
  - Stream states: any sequence of frames gives the state RFC 9113
    §5.1's table gives.
  - The record opener: for any record and any split into chunks, the
    plaintext and the stripped length equal a one-shot open, and any
    tampered byte fails `finish`.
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
    `INITIAL_WINDOW_SIZE` cut, GOAWAY at every point of a stream, a
    cancellation burst larger than `reset_ids_max`, frames split into
    one-byte TLS records, a response followed by `RST_STREAM(NO_ERROR)`
    while the client still sends, and a server that sends only whole
    frames)
  - with deterministic trace hashes
- **`ultrastate_sweep`** (`model-checking`): the connection explored
  against the test server, with deliberate bugs each found.
- **`cargo-mutants`** over `longshore_h2`, configured beside the cache's
  in `.cargo/mutants.toml`.
- **`alloc_guard`**: the steady state (streams opened, data both ways,
  trailers, PINGs, resets, a GOAWAY and its drain) runs with the heap
  sealed. Over TLS, a test binary of its own also hooks AWS-LC's
  allocator (`CRYPTO_set_mem_functions`, which is process-wide and can
  be set once), so an allocation inside AWS-LC fails the test too. The
  TLS handshake is the existing exception.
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
  Google's front end (task 5.2), and the fuzz targets, all before
  `add-grpc` starts.
- **Streaming GCM is a path `longshore_tls` has not used.** Mitigation:
  spike A in task 2.1, before the connection is built, with a stated
  bar; missing it stops the work for a decision instead of falling back
  to a copy.
- **Per-frame receive cost on plain TCP.** Mitigation: spike B, and
  `Op::RecvSpans` if it earns its place; the small-frame bound in any
  case.
- **TLS needs `aws-lc`.** A build without AWS-LC cannot reach Google
  Cloud Storage's gRPC API. Mitigation: none in this change; the
  alternative under *TLS* is the path if that need appears.
- **A server-initiated KeyUpdate would end a connection** (#91, which
  affects HTTP/1.1 too). Mitigation: none was seen on 2026-12-09
  (*Evidence from real servers*); task 5.2 looks again on longer
  connections, and #91 is the fix if one is seen.
- **Per-stream receive memory is pinned.** Mitigation: the plan states
  it, the worked sizing in *Flow control* shows a real one, and callers
  trade memory by planning fewer streams per connection.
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
to offering nothing), the record opener, gathered sealing and its cipher
contexts on `aws-lc`; the existing open and seal are unchanged, so the
HTTP/1.1 client and the cache are unchanged. `Limits` gains the
`stream_rings` class, empty unless set, so existing layouts are
unchanged. `Io` gains `Op::RecvSpans` only if spike B adopts it. No published crate's API changes.

## Open Questions
- Do spikes A and B pass (task 2.1)? A failure of A stops the change for
  a decision.
- Does `Io` need a vectored send for a batch of frame headers and
  payload segments on plain TCP, or are consecutive sends on `SendZc`
  enough? Task 5.1 decides by measurement.
- Does Google's front end send KeyUpdate on connections longer than
  those measured so far? Task 5.2 watches for it.
- Whether `hpack-test-case`'s licence allows vendoring. If it does not,
  Appendix C and the Hegel round trips stand alone.
