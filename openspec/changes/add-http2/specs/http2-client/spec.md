## ADDED Requirements

### Requirement: HTTP/2 client without I/O
`longshore_h2` SHALL provide an HTTP/2 client (RFC 9113). The client SHALL
be a state machine that does no I/O itself. It SHALL run over a
`longshore_stream::Stream` through the `Io` trait, so the same code runs
on `UringIo`, `PosixIo` and `SimIo`. It SHALL be driven from one thread
like `Net` and `Files`: completions routed to it, `tick` called with the
owner's clock, and outcomes taken from `poll`. Over TLS it SHALL require
the `aws-lc` provider; cleartext SHALL work with any build.

#### Scenario: Same code in the simulator
- **WHEN** a stream is opened, sent and received on `SimIo` and again on `UringIo` against the test server
- **THEN** both report the same events for it

#### Scenario: Over TLS
- **WHEN** a connection is made to an endpoint configured for TLS
- **THEN** the client offers ALPN `h2` and sends its preface only after the server has selected `h2`

#### Scenario: Server does not select h2
- **WHEN** a TLS server completes the handshake without selecting `h2`
- **THEN** the connection is closed and the streams waiting on it are refused with `NoAlpn`

#### Scenario: TLS on another provider
- **WHEN** a plan names a TLS endpoint whose setup uses the `ring` or `rustls` provider
- **THEN** `plan` fails with a typed error that names `aws-lc`

#### Scenario: Cleartext with prior knowledge
- **WHEN** a connection is made to an endpoint configured for cleartext HTTP/2
- **THEN** the client sends the preface at once, with no HTTP/1.1 `Upgrade`

### Requirement: Planned at build
`H2Config::plan` SHALL fix, before the first connection:
- endpoints, and connections per endpoint
- streams per connection (`streams_max`), and a ring of recently reset stream ids (`reset_ids_max`)
- the HPACK table sizes, the largest head accepted, and the decoder's field buffer of `max(decoder table size, head_max)` bytes
- the `MAX_FRAME_SIZE` the client advertises
- the per-connection receive buffer, the TLS staging buffer, the send area, and each stream's receive ring sized to `stream_window`
- the largest message a caller holds lent whole (`message_max`), and the stream and connection windows (`stream_window`, `connection_window`)
- the TLS record count at which a connection retires (`tls_records_retire`)
- every bound against a hostile server
- the buffers it adds to its owner's `Limits`: its stream rings in a `stream_rings` class of their own, and its connection buffers, send areas and TLS staging buffers in the small class, leaving the sizes of the large and aligned classes to their own users

It SHALL refuse a plan with a typed error naming the offending setting
when:
- `connection_window` is smaller than `streams_max × stream_window`
- `stream_window` is smaller than `message_max` plus the advertised `MAX_FRAME_SIZE`, or smaller than 65,535 (the RFC 9113 default)
- `stream_window` or `connection_window` is above `2^31 - 1`, or `streams_max × stream_window` overflows
- the advertised `MAX_FRAME_SIZE` is outside `[2^14, 2^24 - 1]`
- `stream_window` or `connection_window` is not a whole multiple of the advertised `MAX_FRAME_SIZE`, or `stream_window` is below twice it
- `streams_max`, connections per endpoint or `reset_ids_max` is zero, or `reset_ids_max` is smaller than `streams_max`
- `tls_records_retire` is above `KEY_RECORDS_MAX - 2`
- a TLS endpoint's setup uses a provider other than `aws-lc`

#### Scenario: Connection window too small for streams
- **WHEN** a plan sets `connection_window` below `streams_max × stream_window`
- **THEN** `plan` fails with a typed error naming `connection_window` and the stream settings

#### Scenario: Stream window smaller than largest held message
- **WHEN** a plan sets `stream_window` below `message_max` plus `MAX_FRAME_SIZE`
- **THEN** `plan` fails with a typed error naming `stream_window`, `message_max` and `MAX_FRAME_SIZE`

#### Scenario: Stream window below RFC default
- **WHEN** a plan sets `stream_window` below 65,535
- **THEN** `plan` fails with a typed error naming `stream_window`

#### Scenario: Window past the RFC maximum
- **WHEN** a plan sets `streams_max` to 1,000 and `stream_window` to 4 MiB, so the connection window would pass `2^31 - 1`
- **THEN** `plan` fails with a typed error naming `connection_window`, and no WINDOW_UPDATE the client could send would be a `FLOW_CONTROL_ERROR`

#### Scenario: Window not in whole frames
- **WHEN** a plan sets `stream_window` to 1,000,000 with the default `MAX_FRAME_SIZE` of 16,384
- **THEN** `plan` fails with a typed error naming `stream_window` and `MAX_FRAME_SIZE`

#### Scenario: Frame size outside the RFC range
- **WHEN** a plan advertises a `MAX_FRAME_SIZE` of 8 KiB or of 2^24
- **THEN** `plan` fails with a typed error naming the frame size

#### Scenario: Stream rings beside other users of the backend
- **WHEN** a plan with a 4 MiB `stream_window` is composed into `Limits` whose large class holds 1 MiB upload buffers for the S3 client
- **THEN** the stream rings are in the `stream_rings` class at 4 MiB, and the large class keeps its 1 MiB size and count

#### Scenario: Reset ring smaller than streams_max
- **WHEN** a plan sets `reset_ids_max` below `streams_max`
- **THEN** `plan` fails with a typed error naming `reset_ids_max` and `streams_max`

#### Scenario: Sealed heap
- **WHEN** streams are opened, data flows both ways, trailers arrive, PINGs are answered, a stream is reset and a GOAWAY drains a connection, with the allocation guard sealed after the TLS handshake and AWS-LC's allocator hooked to the same guard
- **THEN** no allocation is attempted, in Rust or in AWS-LC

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
by the difference, even below zero. It SHALL treat PUSH_PROMISE as a
connection error whenever it arrives.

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

#### Scenario: Frame larger than the connection buffer
- **WHEN** the client advertises a `MAX_FRAME_SIZE` larger than its connection buffer and the server sends a HEADERS frame, a GOAWAY with long debug data and an unknown frame type, each that large
- **THEN** each is consumed in pieces through the connection buffer, the head decodes, the GOAWAY keeps its first 128 bytes of debug data, and the unknown frame is discarded

### Requirement: Streams with heads, bodies and trailers
The client SHALL open streams in fixed slots with a request head. It
SHALL send a body in DATA frames and may end with trailers. It SHALL
report a response's head, its DATA, its trailers and its end as separate
events, so a body and trailers can follow a head for as long as the
stream lives. Each stream's events SHALL fit in a fixed set of slots that
cannot overflow: data that arrives while a `Data` event waits to be
polled SHALL extend that event, and the connection SHALL NOT stop reading
because a caller is slow to poll. A stream reset while a `Data` event
waits SHALL drop that event and reclaim its bytes, except that a
`RST_STREAM(NO_ERROR)` received after the server's END_STREAM SHALL NOT
discard the response (RFC 9113 §8.1): everything queued SHALL be
delivered and the stream SHALL end with `End`, marked as having had its
request body cut short, with its sending stopped and the caller's send
buffers given back. The client SHALL
validate heads in both directions as RFC 9113 §8.1 and §8.2 require:
- pseudo-headers complete and in place
- field names of lowercase `tchar`s only, with `:` only to begin a pseudo-header
- field values with no NUL, CR or LF and no leading or trailing space or tab
- no connection-specific fields
- `te` only `trailers`
- `content-length` equal to the DATA sent or received, except on responses defined to have no content (responses to `HEAD`, `204` and `304`), which may carry a `content-length` with no DATA

It SHALL skip 1xx response heads.

#### Scenario: Trailers after a body
- **WHEN** a response sends a head, three DATA frames, and a HEADERS frame with END_STREAM and no pseudo-headers
- **THEN** the stream reports `Head`, its data, `Trailers` and `End`, in that order

#### Scenario: Response then RST_STREAM(NO_ERROR)
- **WHEN** a server sends a whole response (head, DATA and trailers with END_STREAM) on a stream whose request body is still being sent, and then `RST_STREAM(NO_ERROR)`, before the caller has polled the response's `Data` event
- **THEN** the stream reports `Head`, all of its data, `Trailers` and `End` marked request body cut short, it sends no more DATA, and the caller's send buffers are given back

#### Scenario: Malformed response
- **WHEN** a response head has two `:status` fields, an uppercase field name, or a value containing a CR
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

### Requirement: Closed streams
The client SHALL handle a frame on a closed stream by how the stream
closed (RFC 9113 §5.1):
- On a stream the server closed that still holds its slot, a DATA or HEADERS frame SHALL be a connection error `STREAM_CLOSED`; WINDOW_UPDATE and RST_STREAM SHALL be accepted.
- When the client sends RST_STREAM, the stream's id SHALL enter the `reset_ids_max` ring with the bytes the client sent that the server has not yet credited. While a reset stream holds its slot or its id is in the ring, DATA SHALL be discarded and credited to the connection window, HEADERS and CONTINUATION SHALL be HPACK-decoded and dropped, and WINDOW_UPDATE SHALL credit the entry.
- On an odd id at or below the highest opened that is in neither a slot nor the ring, the client SHALL tolerate the frame as for a reset stream and count it toward `small_frames_max`.
- An id SHALL be idle when it is even and nonzero (stream 0 is the connection, not a stream), or odd and above the highest the client has opened. Any frame but PRIORITY on an idle id SHALL be a connection error `PROTOCOL_ERROR`. PRIORITY on an idle id SHALL be accepted, ignored and counted toward `small_frames_max`, while PRIORITY on stream 0 SHALL be a connection error `PROTOCOL_ERROR` (RFC 9113 §6.3).

#### Scenario: Data after the server ended a stream
- **WHEN** the server sends DATA on a stream after sending END_STREAM on it, and the stream still holds its slot
- **THEN** the connection ends with GOAWAY `STREAM_CLOSED`

#### Scenario: Data on an even stream id
- **WHEN** the client has opened streams 1, 3 and 5 and the server sends DATA on stream 2
- **THEN** the connection ends with GOAWAY `PROTOCOL_ERROR`, and the DATA is neither tolerated nor credited

#### Scenario: PRIORITY on an idle id
- **WHEN** the server sends PRIORITY on stream 9 while the highest stream the client has opened is 5
- **THEN** the frame is ignored and counted toward `small_frames_max`, and the connection continues

#### Scenario: In-flight frames after a reset
- **WHEN** the client resets a download with 4 MiB of window open, and the server's in-flight 16 KiB DATA frames and its response HEADERS arrive afterwards
- **THEN** the DATA is credited to the connection window without entering any ring, the HEADERS are decoded and dropped, none of these frames count toward `small_frames_max`, and the connection continues

#### Scenario: Cancellation burst past reset_ids_max
- **WHEN** a caller resets more streams than `reset_ids_max`, and late HEADERS frames for the forgotten streams arrive within `small_frames_max`
- **THEN** the late HEADERS are still decoded and dropped and counted, the HPACK table stays in step so later heads decode cleanly, and the connection stays healthy

### Requirement: HPACK with bounded tables
The client SHALL decode header blocks as RFC 7541 specifies with a
streaming decoder. Its memory SHALL be bounded by the dynamic table and
one field buffer of `max(decoder table size, head_max)` bytes, whatever
the block's length. It SHALL decode each field into that buffer and
insert it from there, copying an indexed name into the buffer before
any eviction, so an insertion that evicts the entry it names (RFC 7541
§4.4) keeps its name. It SHALL decode Huffman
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

#### Scenario: Insertion that evicts its own name
- **WHEN** the dynamic table is full and a literal with incremental indexing names the oldest entry, so its insertion evicts that entry
- **THEN** the new entry has the evicted entry's name, the field is decoded with it, and the next block decodes correctly

#### Scenario: Round trip
- **WHEN** any sequence of fields, size updates and evictions is encoded by the client's encoder and decoded by its decoder
- **THEN** the decoded fields equal the encoded ones and the two dynamic tables are equal after every block

### Requirement: Lending receive and flow control
The client SHALL receive frame headers, header blocks, control frames,
`Pad Length` bytes and DATA padding into a per-connection receive
buffer, and SHALL place each DATA frame's data bytes straight into the
owning stream's own receive ring (sized to `stream_window`), with no
copy. On plain TCP it SHALL do so with receives sized so that no data
byte lands in the connection buffer and no byte of the next frame lands
in a ring. Over TLS it SHALL do so by opening each record progressively
(`tls-providers`, *Opening a record in parts*), choosing each next
destination from the plaintext already opened, within writable free
space and never over lent bytes, and taking no protocol action until the
record's tag verifies. It SHALL lend received data as ranges of the
stream's ring (two when wrapping) and take them back in the order they
were lent, reclaiming ring space at each return. It SHALL credit a
stream's window by reclaimed bytes and discarded padding, credit the
connection's window by reclaimed and discarded bytes, and SHALL NOT
advertise any window past the writable free space of its stream's ring.
A stream's slot and ring SHALL NOT be reused until the stream is closed
and all of its lent bytes have been given back. It SHALL send a
WINDOW_UPDATE when half a window has been reclaimed, when the window is
spent and any bytes are reclaimed, when the window is below one
`MAX_FRAME_SIZE` and the reclaimed bytes would raise it to at least
one, or when the window is below `message_max` and the reclaimed bytes
would raise it to `message_max` and are at least `MAX_FRAME_SIZE`. Each
update SHALL credit as much of
the reclaimed bytes as leaves the window a whole multiple of the
advertised `MAX_FRAME_SIZE`, carrying the rest to the next update,
except that a spent window with less than one frame reclaimed SHALL be
credited all it is owed.

#### Scenario: Slow consumer
- **WHEN** one stream's consumer does not give back its data and the server keeps sending on another stream
- **THEN** the slow stream fills only its own receive ring and stops receiving once its window is spent, while PING and the other stream continue at full rate

#### Scenario: Holding a message
- **WHEN** a stream receives one message, its consumer holds it while a second message arrives, and then gives back both in order
- **THEN** nothing is reclaimed or credited while the first message is held, both are reclaimed and credited once given back, and a later payload wrapping the end of the ring is received in two parts without overwriting lent bytes

#### Scenario: No update per frame at the smallest window
- **WHEN** `stream_window` is the smallest the plan allows, `message_max` plus `MAX_FRAME_SIZE` rounded up to a whole multiple of it, and a consumer gives back a whole message frame by frame
- **THEN** the client sends fewer WINDOW_UPDATE frames than the message had DATA frames, and the stream never waits on credit it is owed

#### Scenario: Credits in whole frames
- **WHEN** a consumer gives back messages of odd lengths and the server fills every window it is given with frames of at most `MAX_FRAME_SIZE`
- **THEN** every WINDOW_UPDATE leaves its window a whole multiple of `MAX_FRAME_SIZE` except a spent window credited less than one frame, and outside that exception a server sending full frames never has to send a frame shorter than `MAX_FRAME_SIZE` to fill a residual window

#### Scenario: Server that waits for whole frames
- **WHEN** `stream_window` is the smallest the plan allows, the server ends each message with a short frame and sends its next frame only once the window has room for a whole one, and the caller holds each message until its end before giving it back
- **THEN** the client credits the stream before the server would wait, the window has room for at least one whole frame whenever the caller holds no more than one message, and every message completes

#### Scenario: Record holding parts of several frames
- **WHEN** over TLS a record holds the tail of one stream's DATA, a frame header, and the start of another stream's DATA
- **THEN** each stream's bytes land only in its own ring, the frame header lands in the connection buffer, and no window or lending changes until the tag verifies

#### Scenario: Padded HTTP/2 DATA frame
- **WHEN** a server sends a `PADDED` DATA frame with `Pad Length` 200, over plain TCP and over TLS (inside a record, with a record beginning at the `Pad Length` byte, and spanning records)
- **THEN** the `Pad Length` byte and the 200 padding bytes land in the connection buffer and never enter the stream's ring, only the `frame length - 1 - 200` data bytes are lent, and the padding is credited back to the stream and connection windows

#### Scenario: Padded TLS record in the middle of a DATA payload
- **WHEN** over TLS a server sends a padded TLS record whose content is all the middle of a DATA frame's data
- **THEN** destinations are chosen assuming no TLS padding, the inner type byte and padding stay within writable free space without overwriting lent bytes, and only the real data bytes are lent and counted against the windows

#### Scenario: Tampered record
- **WHEN** over TLS a record holding a frame header has a byte or its tag changed
- **THEN** the tag fails, every write from that record is discarded with no protocol action, no lent byte is touched, and the connection ends with a fatal TLS error

#### Scenario: Window overflow
- **WHEN** a WINDOW_UPDATE would raise a window past `2^31 - 1`
- **THEN** the stream, or the connection for stream 0, ends with `FLOW_CONTROL_ERROR`

#### Scenario: Zero increment
- **WHEN** a WINDOW_UPDATE carries an increment of 0
- **THEN** it is treated as `PROTOCOL_ERROR` at the level of the stream it names, or of the connection for stream 0

### Requirement: Sending from registered buffers
The client SHALL send DATA payloads from the caller's registered buffers
without copying them. Frame headers and header blocks SHALL be written
into the connection's send area. Over TLS, each record SHALL be sealed by
gathering its parts (frames from the send area and payloads from the
caller's buffers) into one record (`tls-providers`, *Sealing a record
from parts*). A caller's buffer SHALL stay lent until the completion that
covers its last byte. Each batch SHALL send control frames first, then
HEADERS, then DATA from the streams that have window, in turn, within
the server's frame size and both windows.

#### Scenario: Body larger than the window
- **WHEN** a stream's body is larger than its send window
- **THEN** DATA is sent up to the window, and the rest waits for WINDOW_UPDATE while other streams on the connection continue

#### Scenario: DATA frame in one record
- **WHEN** over TLS a stream sends a 16,375-byte payload from a registered buffer
- **THEN** its 9-byte frame header and the payload are sealed into one record, the payload is read from the caller's buffer and not copied, and no allocation is attempted

#### Scenario: Buffer returned
- **WHEN** the send carrying the last byte of a caller's buffer completes
- **THEN** the caller is told it may reuse the buffer, and not before

### Requirement: Timers on the client's clock
Every deadline and rate-limit window SHALL be chosen and enforced by the
client on `tick`: the SETTINGS acknowledgement, a keepalive PING after a
planned idle time and the connection's close when its acknowledgement is
late, a stream's own deadline, a connection's age and stream-count
limits, and the intervals of the rate limits. A `too_many_pings` signal
SHALL double the endpoint's keepalive time up to a planned maximum, and
the keepalive time SHALL return to its planned value after a planned
time without the signal.

#### Scenario: Silent server
- **WHEN** a connection is idle past the keepalive time and the server answers no PING within the timeout
- **THEN** the connection is closed and its open streams are reported reset by a lost connection

#### Scenario: Too many pings
- **WHEN** the server ends connections with `ENHANCE_YOUR_CALM` and debug data `too_many_pings` again and again
- **THEN** each next connection to that endpoint doubles the keepalive time until it reaches `idle_ping_max`, and no further

#### Scenario: Backoff forgotten
- **WHEN** a connection to that endpoint then stays up for `idle_ping_reset_after` without the signal
- **THEN** the keepalive time returns to its planned value

#### Scenario: Stream deadline
- **WHEN** a stream's deadline passes before it ends
- **THEN** it is reset with `CANCEL` and reported as timed out, and the connection keeps its other streams

### Requirement: GOAWAY, retirement and streams never processed
On GOAWAY the client SHALL open no new stream on that connection, SHALL
report streams above the last stream id as `NotProcessed`, and SHALL let
streams at or below it run to their end. It SHALL accept a later GOAWAY
only if it does not raise the last stream id. It SHALL report a stream
reset with `REFUSED_STREAM` as `NotProcessed`. It SHALL send no stream
again on its own. Over TLS, when either direction's record count reaches
`tls_records_retire`, it SHALL drain the connection with GOAWAY; it
SHALL keep two sent records in hand below `KEY_RECORDS_MAX` for a final
GOAWAY and `close_notify`; and it SHALL report a stream still open when
a direction reaches its hard limit as reset by `TlsRecordLimit`.

#### Scenario: Graceful drain
- **WHEN** the server sends GOAWAY with last stream id 5 while streams 3, 5 and 7 are open
- **THEN** stream 7 is reported `NotProcessed`, streams 3 and 5 run to their end, new streams go to another connection, and the connection closes once 3 and 5 end

#### Scenario: Lower last id
- **WHEN** a second GOAWAY lowers the last stream id from 5 to 3
- **THEN** stream 5 is reported `NotProcessed` if it has not ended

#### Scenario: Ids exhausted
- **WHEN** a connection's next stream id would pass `2^31 - 1`
- **THEN** the connection is retired and new streams open on a new one

#### Scenario: Record limit on a long stream
- **WHEN** a long-lived stream receives records until the connection reaches `tls_records_retire`, and then until the receive direction reaches `KEY_RECORDS_MAX`
- **THEN** the connection drains at the first point with no new stream opened on it, and at the second the stream is reported reset by `TlsRecordLimit`, distinct from a lost connection and from `NotProcessed`, after the client has sealed a final GOAWAY and `close_notify`

### Requirement: Bounded against a hostile server
The client SHALL bound, count and enforce each of, with rate limits
measured per planned interval on the client's clock:
- CONTINUATION frames and bytes per header block
- PINGs awaiting an answer
- SETTINGS and RST_STREAM frames per interval
- empty DATA frames without END_STREAM per stream
- received frames per interval beyond an allowance of `small_frames_max` plus one for every `small_frame_bytes` of DATA data bytes (padding not counted) received in that interval on streams holding their slots or reset streams in the ring, counting every frame except: DATA with at least `data_frame_small` data bytes on a stream holding its slot or a reset stream in the ring; a WINDOW_UPDATE that only restores uncredited credit for bytes the client sent, keeps its window at or below the window's high-water mark, and credits at least `window_update_small` bytes or settles the whole debt; an ACK matching the client's own outstanding PING or SETTINGS; and a stream's final response head and trailers
- over TLS, records carrying less than `record_small` bytes of plaintext (a threshold separate from `data_frame_small`, defaulting below the 1,378-byte plaintext of Google's front end's ~1,395-byte dynamic-record-sizing records, for example 1 KiB) received per interval, beyond one per frame received, past an allowance of `small_records_max` plus one for every `small_frame_bytes` of DATA data bytes received in that interval
- frames above its advertised `MAX_FRAME_SIZE`

A send window's high-water mark SHALL start at the window's initial size,
shift with `INITIAL_WINDOW_SIZE` changes, and move up to the new window
size whenever a counted WINDOW_UPDATE raises the window above it. A
breach SHALL end the connection with GOAWAY and the error code the design
names. Every limit SHALL be a planned setting with a default.

#### Scenario: CONTINUATION flood
- **WHEN** a server sends a HEADERS frame followed by CONTINUATION frames past the header-block limit
- **THEN** the connection ends with GOAWAY `ENHANCE_YOUR_CALM` and memory use stays within the plan

#### Scenario: Small frames flood
- **WHEN** a server sends frames outside the exemptions (1-byte DATA within every window, `PADDED` DATA with no data, PRIORITY frames, empty frames of an unknown type, repeated 1xx heads, unsolicited PING ACKs, repeated GOAWAYs, or WINDOW_UPDATEs raising a window above its high-water mark) faster than `small_frames_max` per interval allows
- **THEN** the connection ends with GOAWAY `ENHANCE_YOUR_CALM` and the receives they cost stay within the bound

#### Scenario: Short frames from a real download
- **WHEN** a server sends a long download at line rate in frames of `MAX_FRAME_SIZE` mixed with short DATA frames at the worst rate measured from Google's front end (144 under 1 KiB in one second, one per 383.6 KiB overall), over TLS with each frame header in a record of its own and with ~1,395-byte (1,378-byte plaintext) dynamic-record-sizing records for the first ~1 MB and again after an idle stall
- **THEN** the ~1,395-byte ramp records (1,378 bytes of plaintext) stay above `record_small`, the allowances grow with the data received, the short frames and short records stay within them, and the connection continues

#### Scenario: Frame split into tiny records
- **WHEN** over TLS a server sends full 16 KiB DATA frames, each split into one-byte records
- **THEN** the short records count beyond one per frame, and the connection ends with GOAWAY `ENHANCE_YOUR_CALM` once an interval's count passes its allowance, long before `tls_records_retire`

#### Scenario: Credit one byte at a time
- **WHEN** a client has sent 1 MiB and the server credits it back in 1-byte WINDOW_UPDATEs
- **THEN** those updates count toward `small_frames_max` and the connection ends with GOAWAY `ENHANCE_YOUR_CALM`

#### Scenario: Upload credits
- **WHEN** a server raises the connection window once at startup and many streams upload while the server credits their sent bytes in WINDOW_UPDATEs of at least `window_update_small` bytes, on open, half-closed and closed streams and on streams the client reset
- **THEN** the startup raise counts once, none of the credits count, and the connection continues

#### Scenario: Caller slow to poll
- **WHEN** a server sends many DATA frames on a stream whose caller polls no events until the window is spent
- **THEN** the stream holds a single `Data` event covering every byte received, the connection keeps reading frames for other streams, and no event is lost

#### Scenario: PING flood
- **WHEN** a server sends PINGs faster than the client may answer within its limit
- **THEN** the connection ends with GOAWAY `ENHANCE_YOUR_CALM`

#### Scenario: Arbitrary bytes
- **WHEN** a client is fed any sequence of bytes after a valid server preface
- **THEN** it reports events or ends the connection with an error, without a panic and within its planned memory

### Requirement: Test server
`longshore_h2` SHALL provide, for tests, an HTTP/2 server connection
driven over `Io`, in a module that no feature gates. It SHALL work plain
and over TLS with ALPN, and its responses SHALL be scriptable: heads,
bodies, trailers and streams in both directions. It SHALL have a
misbehaving mode for every bound and every protocol error the client must
handle.

#### Scenario: Scripted fault
- **WHEN** a test scripts the server to send GOAWAY after stream 3's head
- **THEN** the server sends exactly that, and the client's events are the same on every run with the same seed

### Requirement: Checked against real servers
Before the change is done, the client SHALL have run against Google Cloud
Storage's front end (`storage.googleapis.com` over TLS with ALPN `h2`),
over its XML API and its gRPC endpoint, and against an `h2` server in
`longshore-bench`, over TLS and in cleartext. The frame sizes, windows,
settings and any post-handshake TLS messages each server sent SHALL be
recorded in `bench/results/`.

#### Scenario: Google front end
- **WHEN** objects are fetched over HTTP/2 from a bucket with a bearer token, on one stream and on many at once
- **THEN** the bodies match the stored objects and the run is recorded

#### Scenario: Google's gRPC endpoint
- **WHEN** a hand-framed gRPC `GetObject` call is sent, and a `ReadObject` of a large object is read slowly enough that the server waits on the window
- **THEN** each response, its data and its `grpc-status` trailer are reported, the read's bytes match the stored object, and the run is recorded

#### Scenario: Differential against h2
- **WHEN** the same scripted exchanges run against the in-tree test server and against an `h2` server
- **THEN** the client reports the same events from both
