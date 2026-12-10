## ADDED Requirements

### Requirement: HTTP/2 connection explored
The HTTP/2 client SHALL be explored with one connection and three
streams against the simulator's HTTP/2 test server, plain and over TLS.
The scenarios SHALL include:
- resets, by either side
- short sends and partial receives
- delays
- a server that sends GOAWAY, RST_STREAM, `REFUSED_STREAM` or a lowered
  `INITIAL_WINDOW_SIZE` at any point
- a consumer that gives data back late, and one that holds each message
  until its end
- frames arriving for streams the client has reset
- a server that ends its response and then sends `RST_STREAM(NO_ERROR)`
  while the client is still sending
- a server that sends only whole frames, waiting for room for one

Runs SHALL have stated bounds on faults, departures from the first order
of completions, and steps. The exploration SHALL check that:
- every stream ends exactly once, with `End`, `Reset` or `NotProcessed`
- a stream's events carry the head, data and trailers the server sent on
  that stream and no other, in order
- `NotProcessed` is reported only for streams above a GOAWAY's last
  stream id or refused with `REFUSED_STREAM`
- no stream opens on a draining connection
- every window agrees with the server's view of it
- no byte of one stream lands in another stream's receive ring, and no
  window is advertised past the writable free space of its stream's ring
- stream and connection windows are credited only by reclaimed or
  discarded bytes, every lent range is freed once given back, and no
  stream slot is reused while bytes of its ring remain lent
- the HPACK tables of client and server are equal after every header
  block, including blocks on streams the client has reset
- a stream whose consumer gives back everything, on a server with data
  to send, always progresses
- where nothing is left to decide, no operation is pending

Coverage SHALL be measured over the stream's statechart.

#### Scenario: Runs to completion
- **WHEN** the HTTP/2 exploration runs within its bounds
- **THEN** every property holds, every `sometimes` property is reached, and its report states the bounds

#### Scenario: Faults covered
- **WHEN** the exploration finishes
- **THEN** a reset has been reached while a head, a body and trailers are each being received, and GOAWAY has been reached with streams on both sides of its last stream id

#### Scenario: Window not returned
- **WHEN** the client is changed so that reclaiming given-back bytes does not credit its stream's window
- **THEN** the exploration fails on the progress property and prints a list that replays the failure

#### Scenario: Response dropped on RST_STREAM(NO_ERROR)
- **WHEN** the client is changed so that a `RST_STREAM(NO_ERROR)` after the server's END_STREAM discards the waiting response
- **THEN** the exploration fails on the stream's events and prints a list that replays the failure

#### Scenario: No credit for a server waiting on a whole frame
- **WHEN** the client is changed so that a window below one frame is not credited until it is spent, against the server that sends only whole frames
- **THEN** the exploration fails on the progress property and prints a list that replays the failure

#### Scenario: Processed stream reported not processed
- **WHEN** the client is changed so that streams at or below a GOAWAY's last stream id are reported `NotProcessed`
- **THEN** the exploration fails and prints a list that replays the failure

#### Scenario: Table out of step
- **WHEN** the client is changed so that a head over the limit, or a head on a reset stream, is discarded without being decoded
- **THEN** the exploration fails on the next head's contents and prints a list that replays the failure
