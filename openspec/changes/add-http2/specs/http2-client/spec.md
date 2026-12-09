## ADDED Requirements

### Requirement: HTTP/2 client without I/O
`longshore_h2` SHALL provide an HTTP/2 client (RFC 9113). The client SHALL
be a state machine that does no I/O itself. It SHALL run over a
`longshore_stream::Stream` through the `Io` trait, so the same code runs
on `UringIo`, `PosixIo` and `SimIo`. It SHALL be driven from one thread
like `Net` and `Files`: completions routed to it, `tick` called with the
owner's clock, and outcomes taken from `poll`.

#### Scenario: Same code in the simulator
- **WHEN** a stream is opened, sent and received on `SimIo` and again on `UringIo` against the test server
- **THEN** both report the same events for it

#### Scenario: Over TLS
- **WHEN** a connection is made to an endpoint configured for TLS
- **THEN** the client offers ALPN `h2` and sends its preface only after the server has selected `h2`

#### Scenario: Server does not select h2
- **WHEN** a TLS server completes the handshake without selecting `h2`
- **THEN** the connection is closed and the streams waiting on it are refused with `NoAlpn`

#### Scenario: Cleartext with prior knowledge
- **WHEN** a connection is made to an endpoint configured for cleartext HTTP/2
- **THEN** the client sends the preface at once, with no HTTP/1.1 `Upgrade`

### Requirement: Planned at build
`H2Config::plan` SHALL fix, before the first connection:
- endpoints, and connections per endpoint
- streams per connection (`streams_max`) and a fixed ring of recently locally-reset stream ids (`reset_ids_max`, entry added when the client sends `RST_STREAM`, each entry holding the stream id and its remaining uncredited sent bytes)
- the HPACK table sizes
- the largest head accepted
- the per-connection receive buffer (holding at least a full record's plaintext), the TLS ciphertext staging buffer (at least one maximum TLS record over TLS), the send area, and each stream's receive ring sized to `stream_window`
- the largest message a caller holds lent whole (`message_max`), and the stream and connection windows (`stream_window`, `connection_window`)
- every bound against a hostile server

It SHALL refuse a plan with a typed error naming the offending setting
when:
- `connection_window` is smaller than `streams_max × stream_window`
- `stream_window` is smaller than `message_max`
- `stream_window` is smaller than 65,535 (the RFC 9113 default)
- `reset_ids_max` is smaller than `streams_max`

#### Scenario: Connection window too small for streams
- **WHEN** a plan sets `connection_window` below `streams_max × stream_window`
- **THEN** `plan` fails with a typed error naming `connection_window` and the stream settings

#### Scenario: Stream window smaller than largest held message
- **WHEN** a plan sets `stream_window` below `message_max`
- **THEN** `plan` fails with a typed error naming `stream_window` and `message_max`

#### Scenario: Stream window below RFC default
- **WHEN** a plan sets `stream_window` below 65,535
- **THEN** `plan` fails with a typed error naming `stream_window`

#### Scenario: Reset ring smaller than streams_max
- **WHEN** a plan sets `reset_ids_max` below `streams_max`
- **THEN** `plan` fails with a typed error naming `reset_ids_max` and `streams_max`

#### Scenario: Sealed heap
- **WHEN** streams are opened, data flows both ways, trailers arrive, PINGs are answered, a stream is reset and a GOAWAY drains a connection, with the allocation guard sealed after the TLS handshake
- **THEN** no allocation is attempted

### Requirement: Connection setup and settings
The client SHALL send the connection preface and a SETTINGS frame with
`ENABLE_PUSH = 0` and `MAX_CONCURRENT_STREAMS = 0`, plus its planned
window, frame, header-table and header-list settings. It SHALL then
raise the connection window with a WINDOW_UPDATE on stream 0. It SHALL
treat its own settings as applying to the server only once the server
acknowledges them, and SHALL end the connection with `SETTINGS_TIMEOUT`
if no acknowledgement arrives within the planned time. It SHALL apply
the server's settings as they arrive. A change to the server's
`INITIAL_WINDOW_SIZE` SHALL move the send window of every open stream
by the difference, even below zero.

#### Scenario: Settings never acknowledged
- **WHEN** the server sends no SETTINGS acknowledgement within the planned timeout
- **THEN** the connection ends with GOAWAY `SETTINGS_TIMEOUT` and its streams are reported reset

#### Scenario: Window cut mid-stream
- **WHEN** the server lowers `INITIAL_WINDOW_SIZE` while a stream has sent part of its body
- **THEN** that stream's send window drops by the difference, possibly below zero, and it sends no more DATA until WINDOW_UPDATE frames bring it above zero

#### Scenario: Server limits concurrency
- **WHEN** the server's `MAX_CONCURRENT_STREAMS` is below the planned streams per connection
- **THEN** no more than the server's limit are open on that connection at once

#### Scenario: Push refused
- **WHEN** the server sends PUSH_PROMISE
- **THEN** the connection ends with GOAWAY `PROTOCOL_ERROR`

### Requirement: Streams with heads, bodies and trailers
The client SHALL open streams in fixed slots with a request head. It
SHALL send a body in DATA frames and may end with trailers. It SHALL
report a response's head, its DATA, its trailers and its end as separate
events, so a body and trailers can follow a head for as long as the
stream lives. Each stream's events SHALL fit in a fixed set of slots that
cannot overflow: data that arrives while a `Data` event waits to be
polled SHALL extend that event, and the connection SHALL NOT stop reading
because a caller is slow to poll. It SHALL validate heads in both directions as RFC 9113
§8.1 and §8.2 require:
- pseudo-headers complete and in place
- lowercase field names
- no connection-specific fields
- `te` only `trailers`
- `content-length` equal to the DATA sent or received, except on responses defined to have no content (responses to `HEAD`, `204` and `304`), which may carry a `content-length` with no DATA

It SHALL skip 1xx response heads. On any closed stream — whether it
still holds its slot, has an entry in the `reset_ids_max` ring (added
when the client sends `RST_STREAM`), was evicted from that ring, or
closed after the server's `END_STREAM` or peer `RST_STREAM` — the client
SHALL tolerate late frames: `HEADERS` and `CONTINUATION` SHALL still be
HPACK-decoded (RFC 9113 §4.3) and dropped so the dynamic table stays in
step, `DATA` SHALL be discarded through the connection buffer and
credited back to the connection window, and those closed-stream frames
SHALL count toward `small_frames_max`.

#### Scenario: Trailers after a body
- **WHEN** a response sends a head, three DATA frames, and a HEADERS frame with END_STREAM and no pseudo-headers
- **THEN** the stream reports `Head`, its data, `Trailers` and `End`, in that order

#### Scenario: Malformed response
- **WHEN** a response head has two `:status` fields or an uppercase field name
- **THEN** the stream is reset with `PROTOCOL_ERROR` and reported as malformed, and other streams on the connection continue

#### Scenario: Content length disagrees
- **WHEN** the DATA received for a response that carries content differs from its `content-length`
- **THEN** the stream is reset with `PROTOCOL_ERROR`

#### Scenario: No-content response with content-length
- **WHEN** a response to a `HEAD` request, or a `204` or `304` response, carries a non-zero `content-length` and no DATA
- **THEN** the response is accepted and the stream ends normally

#### Scenario: Head over the limit
- **WHEN** a response head exceeds the planned largest head
- **THEN** the head is still decoded so the HPACK table stays in step, its fields are discarded, the stream is reset with `CANCEL` and reported `HeadTooLarge`, and the next head on the connection decodes correctly

#### Scenario: Request refused locally
- **WHEN** a request head would exceed the server's `MAX_HEADER_LIST_SIZE`, or names a connection-specific field
- **THEN** `open` refuses it and nothing is sent

#### Scenario: Cancellation burst past reset_ids_max
- **WHEN** a caller resets more streams than `reset_ids_max` (evicting the oldest reset entries) and late `HEADERS` frames for the evicted streams then arrive within `small_frames_max`
- **THEN** the late `HEADERS` are still HPACK-decoded and dropped (counting toward `small_frames_max`), the HPACK dynamic table stays in step so subsequent heads on new streams decode cleanly, and the connection stays healthy

### Requirement: HPACK with bounded tables
The client SHALL decode header blocks as RFC 7541 specifies with a
streaming decoder. Its memory SHALL be bounded by the dynamic table and
the largest head, whatever the block's length. It SHALL decode Huffman
strings from a constant table, refusing EOS and invalid padding. It SHALL
encode with a dynamic table of its own, indexing only fields the caller
marks to repeat and sending fields marked sensitive as never-indexed. It
SHALL emit a size update when the server's `HEADER_TABLE_SIZE` changes.

#### Scenario: Repeated token
- **WHEN** ten requests on one connection each carry the same `authorization` field marked to repeat
- **THEN** the field's value is sent once and the nine later requests refer to it by index

#### Scenario: Sensitive field
- **WHEN** a field is marked sensitive
- **THEN** it is sent as a literal never indexed, on every request

#### Scenario: Table size update out of bounds
- **WHEN** a header block carries a dynamic table size update above the size the client advertised
- **THEN** the connection ends with GOAWAY `COMPRESSION_ERROR`

#### Scenario: Round trip
- **WHEN** any sequence of fields, size updates and evictions is encoded by the client's encoder and decoded by its decoder
- **THEN** the decoded fields equal the encoded ones and the two dynamic tables are equal after every block

### Requirement: Lending receive and flow control
The client SHALL receive frame headers, HEADERS/CONTINUATION blocks,
control frames, HTTP/2 DATA `Pad Length` bytes and trailing HTTP/2 DATA
padding into a per-connection receive buffer (holding at least a full
record's plaintext), and SHALL direct only each DATA frame's data bytes
(for a `PADDED` DATA frame, `frame length - 1 - Pad Length`, never the
`Pad Length` byte or trailing HTTP/2 padding, and never DATA for a
closed or reset stream) straight into the owning stream's own receive
ring (sized to `stream_window`). On plain TCP, the sized receive into a stream's ring applies only once
the DATA frame header and (when `PADDED`) its `Pad Length` byte have
been consumed (by a separate 1-byte receive into the connection buffer
when `PADDED`), so the next byte is a data byte; the client SHALL then
issue a receive sized to the remaining data bytes (bounded by the ring's
writable free space, received in two parts when crossing the end of the
ring), and SHALL receive any trailing HTTP/2 padding into the connection
buffer and discard it. Over TLS, the client SHALL use the existing AEAD
open only once the current frame's header and (when `PADDED`) its
`Pad Length` byte have been consumed (so the next plaintext byte is a
data byte) and the remaining data bytes (excluding any HTTP/2 padding)
cover the record (assuming no TLS padding) and fit in that destination's
writable free space (with room for its TLS 1.3 inner content-type byte,
TLS padding and, on `rustls`, tag); otherwise it SHALL use TLS scatter
open (including when a record begins at a frame header or at a `PADDED`
DATA frame's `Pad Length` byte, contains an embedded frame header or
HTTP/2 DATA padding, wraps the end of a stream's ring, or has trailing
scratch overflowing into the connection buffer). Over TLS, on `aws-lc`
scatter open SHALL choose destinations progressively assuming no TLS
padding and strictly bounded by each destination's writable free space
(never past it and never over lent bytes): a frame header decrypted
inside a record — and, for a `PADDED` DATA frame, its `Pad Length` byte
decrypted into the connection buffer — is parsed provisionally solely to
pick subsequent destinations within writable free space, directing only
the data bytes (`frame length - 1 - Pad Length`) to the stream's ring
and trailing HTTP/2 padding to the connection buffer; a header or
`Pad Length` whose parse fails, or that names a closed stream or a
stream without room, sends the rest of the record to the connection
buffer (tampered bytes can only steer where decrypted bytes land within
writable free space, never over lent bytes, and nothing acts on them
before verification). On `ring` and `rustls`, a straddling record SHALL
be opened in place in the TLS staging buffer and its verified parts
copied out to their destinations. On every provider, all protocol action
(errors, state changes, window and lending accounting) SHALL wait until
the tag verifies, and a failed tag SHALL discard every write and end the
connection with a fatal TLS error. The TLS 1.3 inner content-type byte,
TLS padding (and with `rustls` the tag) may land as scratch in writable
free space, and after the tag verifies any bytes past the real content
SHALL NOT be lent or counted as payload. It SHALL lend received DATA
bytes to the stream as ranges of that stream's ring (two ranges when
wrapping). Segments may be given back in any order, but each stream's
ring SHALL be reclaimed only from its oldest lent byte. The client SHALL
credit a stream's window only by reclaimed bytes or discarded HTTP/2
DATA padding (`Pad Length` and trailing padding, not out-of-order
given-back bytes), SHALL credit the connection's window by reclaimed or
discarded bytes (including HTTP/2 DATA `Pad Length` and padding, and
DATA for closed or reset streams whether or not covered by the
`reset_ids_max` ring, which also counts toward `small_frames_max`), and SHALL NOT advertise any window
past the writable free space of its stream's ring. A stream's slot and
receive ring SHALL NOT be reused until the stream is closed and all of
its lent segments have been given back. It SHALL send WINDOW_UPDATE
frames once half a stream window has accumulated, or sooner when the
remaining stream or connection window falls below `message_max`.

#### Scenario: Slow consumer
- **WHEN** one stream's consumer does not give back its segments and the server keeps sending on another stream
- **THEN** the slow stream fills only its own receive ring and stops receiving once its window is spent, while PING and the other stream continue at full rate

#### Scenario: Out-of-order give-back and wrap-around
- **WHEN** a stream receives two messages filling its ring, the consumer gives back the newer message while holding the older one, and later gives back the older message before another payload wraps the end of the ring
- **THEN** no space is reclaimed and no window is credited while the older message is held (stalling only that stream while PING and other streams continue), both messages' space is reclaimed and credited once the older message is given back, and the wrapping payload is received or opened in two parts without overwriting lent bytes

#### Scenario: Padded TLS record in the middle of a DATA payload
- **WHEN** over TLS a server sends a padded TLS 1.3 record whose content is entirely the middle of a DATA frame's data bytes (with more data bytes left in the frame than the record holds, not counting any HTTP/2 padding)
- **THEN** destinations are chosen assuming no TLS padding within writable free space, the inner content-type byte and zero padding (and tag on `rustls`) stay within writable free space without overwriting lent bytes, and once the tag verifies only the real data bytes are lent and counted against the stream and connection windows

#### Scenario: Padded HTTP/2 DATA frame
- **WHEN** a server sends a `PADDED` DATA frame (with `Pad Length` 200) on an open stream over plain TCP or over TLS (embedded in a record, with a record beginning right at the `Pad Length` byte after the 9-byte header ended the previous record, or spanning records)
- **THEN** over TLS a record beginning at the `Pad Length` byte uses scatter open rather than the single-destination AEAD open (and on plain TCP `Pad Length` uses a separate 1-byte receive into the connection buffer), the `Pad Length` byte and the 200 trailing HTTP/2 padding bytes land in the connection buffer and never enter the stream's receive ring, only the `frame length - 1 - 200` data bytes enter the stream's ring and are lent, and the discarded `Pad Length` and padding bytes are credited back to the stream and connection windows

#### Scenario: Window overflow
- **WHEN** a WINDOW_UPDATE would raise a window past `2^31 - 1`
- **THEN** the stream, or the connection for stream 0, ends with `FLOW_CONTROL_ERROR`

#### Scenario: Zero increment
- **WHEN** a WINDOW_UPDATE carries an increment of 0
- **THEN** it is treated as `PROTOCOL_ERROR` at the level of the stream it names, or of the connection for stream 0

### Requirement: Sending from registered buffers
The client SHALL send DATA payloads from the caller's registered buffers.
Frame headers and header blocks SHALL be written into the connection's
send area, and payloads SHALL NOT be copied, except where TLS seals them
from the caller's buffer. A caller's buffer SHALL stay lent until the
completion that covers its last byte. Each batch SHALL send control frames
first, then HEADERS, then DATA from the streams that have window, in turn,
within the server's frame size and both windows.

#### Scenario: Body larger than the window
- **WHEN** a stream's body is larger than its send window
- **THEN** DATA is sent up to the window, and the rest waits for WINDOW_UPDATE while other streams on the connection continue

#### Scenario: Buffer returned
- **WHEN** the send carrying the last byte of a caller's buffer completes
- **THEN** the caller is told it may reuse the buffer, and not before

### Requirement: Timers on the client's clock
Every deadline SHALL be chosen and enforced by the client on `tick`: the
SETTINGS acknowledgement, a keepalive PING after a planned idle time and
the connection's close when its acknowledgement is late, a stream's own
deadline, and a connection's age and stream-count limits.

#### Scenario: Silent server
- **WHEN** a connection is idle past the keepalive time and the server answers no PING within the timeout
- **THEN** the connection is closed and its open streams are reported reset by a lost connection

#### Scenario: Too many pings
- **WHEN** the server ends a connection with `ENHANCE_YOUR_CALM` and debug data `too_many_pings`
- **THEN** the next connection to that endpoint uses twice the keepalive time

#### Scenario: Stream deadline
- **WHEN** a stream's deadline passes before it ends
- **THEN** it is reset with `CANCEL` and reported as timed out, and the connection keeps its other streams

### Requirement: GOAWAY and streams never processed
On GOAWAY the client SHALL open no new stream on that connection, SHALL
report streams above the last stream id as `NotProcessed`, and SHALL let
streams at or below it run to their end. It SHALL accept a later GOAWAY
only if it does not raise the last stream id. It SHALL report a stream
reset with `REFUSED_STREAM` as `NotProcessed`. It SHALL send no stream
again on its own.

#### Scenario: Graceful drain
- **WHEN** the server sends GOAWAY with last stream id 5 while streams 3, 5 and 7 are open
- **THEN** stream 7 is reported `NotProcessed`, streams 3 and 5 run to their end, new streams go to another connection, and the connection closes once 3 and 5 end

#### Scenario: Lower last id
- **WHEN** a second GOAWAY lowers the last stream id from 5 to 3
- **THEN** stream 5 is reported `NotProcessed` if it has not ended

#### Scenario: Ids exhausted
- **WHEN** a connection's next stream id would pass `2^31 - 1`
- **THEN** the connection is retired and new streams open on a new one

### Requirement: Bounded against a hostile server
The client SHALL bound, count and enforce each of (with rate limits
measured per planned interval on the client's clock rather than per
`tick`):
- CONTINUATION frames and bytes per header block
- PINGs awaiting an answer, and the rate at which PINGs are answered per interval on the client's clock
- SETTINGS and RST_STREAM frames per interval on the client's clock
- empty DATA frames without END_STREAM per stream
- every received frame per interval on the client's clock (`small_frames_max`) except the exact exemptions: a `DATA` frame on a non-closed stream carrying at least `data_frame_small` data bytes (not counting HTTP/2 padding, so `PADDED` DATA with fewer than `data_frame_small` data bytes, including zero data bytes, and `DATA` on a closed stream are counted); a `WINDOW_UPDATE` that only restores credit for uncredited bytes the client actually sent — on stream 0 or on any stream still holding its slot (open, half-closed local, half-closed remote, or closed, keeping that window at or below its high-water mark, where any credit beyond uncredited sent bytes counts and a counted window-raising `WINDOW_UPDATE` moves that window's high-water mark up to the new window size so later credits up to it are exempt), or on a locally-reset stream (entry added to the planned `reset_ids_max` ring when the client sends `RST_STREAM`) while its entry remains in the ring and only up to that entry's remaining uncredited sent bytes (once evicted, for credit beyond those bytes, or for late `WINDOW_UPDATE` frames on a stream not locally reset after its slot is released — which RFC 9113 §5.1 permits only briefly after `END_STREAM`, while a server may still credit during an upload in `half-closed (remote)` while the slot is held — the frame counts); an ACK matching the client's own outstanding `PING` or `SETTINGS`; and an active stream's final (non-1xx) response head and its trailers (including any `CONTINUATION` frames completing them, bounded by `block_max`; late `HEADERS`/`CONTINUATION` on a closed stream are still HPACK-decoded and dropped and count toward `small_frames_max`)
- frames above its advertised `MAX_FRAME_SIZE`

A breach SHALL end the connection with GOAWAY and the error code the
design names. Every limit SHALL be a planned setting with a default.

#### Scenario: CONTINUATION flood
- **WHEN** a server sends a HEADERS frame followed by CONTINUATION frames past the header-block limit
- **THEN** the connection ends with GOAWAY `ENHANCE_YOUR_CALM` and memory use stays within the plan

#### Scenario: Small frames flood
- **WHEN** a server sends non-exempt frames — such as 1-byte DATA frames within every window, `PADDED` DATA frames with zero data bytes, 5-byte PRIORITY frames, zero-length frames of an unknown type, repeated `1xx` response heads, unsolicited `PING` ACKs, repeated `GOAWAY` frames, or `WINDOW_UPDATE` frames that raise a window above its high-water mark — faster than `small_frames_max` per interval on the client's clock allows
- **THEN** the connection ends with GOAWAY `ENHANCE_YOUR_CALM` and the receives they cost stay within the bound

#### Scenario: Upload with many small WINDOW_UPDATEs
- **WHEN** a server raises the connection window once at startup (moving its high-water mark up to the new size) and many concurrent streams upload data while the server sends many small `WINDOW_UPDATE` frames that only restore credit for uncredited bytes the client actually sent (on stream 0, on streams still holding their slot in open, half-closed local/remote, or closed state keeping each window at or below its high-water mark, and on recently locally-reset streams whose entry remains in the `reset_ids_max` ring up to their remaining uncredited sent bytes), alongside final response heads, trailers, and ACKs matching the client's own outstanding `PING` and `SETTINGS`
- **THEN** none of the credit-restoring `WINDOW_UPDATE`s, matching ACKs, final response heads or trailers count toward `small_frames_max`, and the connection continues without `ENHANCE_YOUR_CALM`

#### Scenario: Caller slow to poll
- **WHEN** a server sends many DATA frames on a stream whose caller polls no events until the window is spent
- **THEN** the stream holds a single `Data` event covering every byte received, the connection keeps reading frames for other streams, and no event is lost

#### Scenario: PING flood
- **WHEN** a server sends PINGs faster than the client may answer within its per-interval budget
- **THEN** the connection ends with GOAWAY `ENHANCE_YOUR_CALM`

#### Scenario: Arbitrary bytes
- **WHEN** a client is fed any sequence of bytes after a valid server preface
- **THEN** it reports events or ends the connection with an error, without a panic and within its planned memory

### Requirement: Test server behind sim
`longshore_h2` SHALL provide, behind the `sim` feature, an HTTP/2 server
connection driven over `Io`. It SHALL work plain and over TLS with ALPN,
and its responses SHALL be scriptable: heads, bodies, trailers and
streams in both directions. It SHALL have a misbehaving mode for every
bound and every protocol error the client must handle.

#### Scenario: Scripted fault
- **WHEN** a test scripts the server to send GOAWAY after stream 3's head
- **THEN** the server sends exactly that, and the client's events are the same on every run with the same seed

### Requirement: Checked against real servers
Before the change is done, the client SHALL have run against Google Cloud
Storage's front end (`storage.googleapis.com` over TLS with ALPN `h2`),
over its XML API and its gRPC endpoint, and against an `h2` server in
`longshore-bench`, over TLS and in cleartext. The frame sizes, windows and settings
each server sent SHALL be recorded in `bench/results/`.

#### Scenario: Google front end
- **WHEN** objects are fetched over HTTP/2 from a bucket with a bearer token, on one stream and on many at once
- **THEN** the bodies match the stored objects and the run is recorded

#### Scenario: Google's gRPC endpoint
- **WHEN** a hand-framed gRPC `GetObject` call is sent, and a `ReadObject` of a large object is read slowly enough that the server waits on the window
- **THEN** each response, its data and its `grpc-status` trailer are reported, the read's bytes match the stored object, and the run is recorded

#### Scenario: Differential against h2
- **WHEN** the same scripted exchanges run against the in-tree test server and against an `h2` server
- **THEN** the client reports the same events from both
