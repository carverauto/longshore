# reported-operations Specification

## Purpose
TBD - created by archiving change add-reported-operations. Update Purpose after archive.
## Requirements
### Requirement: Operations that report what the store answered
The store and the shareable client SHALL provide `put`, `head` and `get`
operations that end with a report of what happened and do not turn the
store's status into success or failure.

#### Scenario: Stored
- **WHEN** `put` is called and the store answers 200
- **THEN** the report is `Answered` with status 200 and the `ETag`, version id and checksums the response carried

#### Scenario: Refused because the object exists
- **WHEN** `put` with `no_clobber` is called for a key that holds an object
- **THEN** the report is `Answered` with status 412, the object is unchanged, and no further request is made to compare it

#### Scenario: A header the store did not send
- **WHEN** encryption is asked for and the store's answer carries no encryption header
- **THEN** the answer's encryption is absent

### Requirement: A limit of attempts and time per operation
Each such operation SHALL take the number of requests it may send and an
optional deadline on the monotonic clock, and SHALL send no request beyond
either.

#### Scenario: One attempt
- **WHEN** an operation limited to one attempt is answered 503, or its connection closes without an answer
- **THEN** exactly one request reaches the store and the operation ends

#### Scenario: Deadline already past
- **WHEN** an operation is started with a deadline that has passed
- **THEN** it ends as not sent and no connection is opened

#### Scenario: Deadline during a request
- **WHEN** the deadline passes while a request is waiting for its answer
- **THEN** the request is cancelled, the operation ends as unknown, and no further attempt is made

### Requirement: Not sent, answered and unknown are told apart
A report SHALL say whether nothing was sent, whether the store answered the
last request sent, or whether a request was sent and got no answer, and SHALL
count the requests sent and the ones left unanswered.

#### Scenario: Answer lost
- **WHEN** the store carries out a `put` and the connection closes before its answer arrives
- **THEN** the report is `Unknown` with one request sent and one unanswered

#### Scenario: Retry after a lost answer
- **WHEN** two attempts are allowed, the first answer is lost and the second request is refused with 412
- **THEN** the report is `Answered` with status 412 and counts one unanswered request

### Requirement: The result marks the end of physical work
The result of such an operation, and the buffer it borrowed, SHALL be
delivered only after the I/O thread has finished with the operation and the
kernel no longer uses the buffer.

#### Scenario: Cancelled by a deadline
- **WHEN** a deadline cancels a request in progress
- **THEN** the result arrives after the cancelled operations have completed, and the buffer can carry the next operation at once

#### Scenario: I/O thread failure
- **WHEN** an I/O thread fails while a request that was sent is in progress
- **THEN** the operation ends as unknown, not as closed

### Requirement: Reads bound to an identity
`head` and `get` SHALL accept an expected `ETag`, sent as `If-Match`, and a
version id, sent as `versionId`, and SHALL report the response's `ETag`,
version id, length and exact `Content-Range`.

#### Scenario: Another object at the key
- **WHEN** `get` is called with an `ETag` the object does not have
- **THEN** the report is `Answered` with status 412 and no object bytes are delivered

#### Scenario: A range cut short
- **WHEN** a range that runs past the end of the object is asked for
- **THEN** the answer's `Content-Range` is the range the store served

### Requirement: Encryption and SHA-256 options
`put` SHALL accept a request for SSE-S3 encryption and a SHA-256 of the body
supplied by the caller, sent in place of the CRC-64/NVME, without the client
hashing the body with SHA-256.

#### Scenario: Body does not match its SHA-256
- **WHEN** `put` is called with a SHA-256 that is not the body's and the store checks it
- **THEN** the report is `Answered` with status 400 and nothing is stored

### Requirement: Evidence of the request sent
A report SHALL carry, for the last request handed to the kernel, its method,
its date, the names of its signed headers and the SHA-256 of the canonical
request its signature covers, and SHALL carry no key, signature or session
token. It SHALL carry none when nothing was sent.

#### Scenario: Rebuilt from expected values
- **WHEN** the canonical request is written out from the method, path, query and headers the caller asked for and the date reported
- **THEN** its SHA-256 equals the one in the report

#### Scenario: Nothing sent
- **WHEN** an operation ends as not sent
- **THEN** the report has no request evidence

### Requirement: Reading a part of a multipart upload
The store SHALL provide `get_part` and `get_part_with`, which read part
`number` of an upload of a key, or one inclusive byte range of that part,
into a caller's buffer, within a limit of attempts and time, and end with a
report as `get` does. The report's answer SHALL carry the upload's state as
the store gave it (in progress or completed), or none when the store gave
none, besides the status, `ETag`, `Content-Range`, version id, encryption
and checksums `get` reports. A request for a whole part SHALL ask for the
part's checksums and SHALL check a CRC-64/NVME the store returns against
the bytes received, retrying a mismatch within the limit. The operations
SHALL refuse, before sending anything, a part number outside 1 to 10,000,
a range whose first byte is past its last, and a Google Cloud Storage
store. A 2xx answer that carries no upload state SHALL be documented as
not a `GetPart` answer, whose bytes are not the part.

#### Scenario: A part of an upload in progress
- **WHEN** `get_part` asks for part 2 of an upload in progress whose part 2 is stored
- **THEN** the report is answered with status 200, the part's bytes in the buffer, its `ETag`, and the upload's state in progress

#### Scenario: A range of a part of a completed upload
- **WHEN** `get_part` asks for bytes 10 to 19 of part 1 of a completed upload
- **THEN** the report is answered with status 206, those ten bytes, a `Content-Range` of `bytes 10-19/<part size>`, and the upload's state completed

#### Scenario: A part not yet stored
- **WHEN** `get_part` asks for a part number the upload has not stored
- **THEN** the report is answered with status 404 and the code `NoSuchPart` is in `said`, distinct from `NoSuchUpload` for an upload that does not exist

#### Scenario: A store that does not know GetPart
- **WHEN** a store answers a `get_part` request with a 2xx and no upload state
- **THEN** the report is answered with that status and no upload state, and the operation's documentation says such bytes are not the part

#### Scenario: A range past the end of the part
- **WHEN** `get_part` asks for a range that starts past the part's last byte
- **THEN** the report is answered with status 416 and no bytes are taken for the part

#### Scenario: Damaged on the way
- **WHEN** a whole part arrives whose CRC-64/NVME does not match the one the store returned
- **THEN** it is asked for again within the limit, and if every attempt is damaged the report says `verified` is false

#### Scenario: Refused before sending
- **WHEN** `get_part` is called with part number 0, or on a Google Cloud Storage store
- **THEN** it returns an error at once and no request is sent

