# cache-serving Specification

## Purpose
How the cache (`longshore_s3_cache`) answers S3 clients: GET and HEAD
whole, ranged and conditional from memory, disk or the origin, other
calls relayed whole, request verification with SigV4, bounds on slow
clients, and TLS.
> **Addendum, 2026-12-22:** it was decided to remove the experimental S3
> cache (carverauto/longshore#105, change `remove-s3-cache`). It was buggy
> and never used. The code is gone; this specification is kept for history
> only and describes nothing in the repository.

## Requirements
### Requirement: An S3 endpoint for reads
The system SHALL serve, over HTTP/1.1 on kept-alive connections, S3's GET of an object (whole, or one byte range, including a suffix range and an open-ended one) and HEAD of an object, with the status, `Content-Length`, `Content-Range`, `ETag`, `Last-Modified` and `Accept-Ranges` S3 would send, so that an S3 client pointed at the cache reads through it unchanged.

#### Scenario: A whole object
- **WHEN** a client GETs an object the cache holds
- **THEN** it receives 200 with the object's bytes, length and ETag

#### Scenario: A range
- **WHEN** a client GETs `bytes=100-199` of an object of 1,000 bytes
- **THEN** it receives 206 with those 100 bytes and `Content-Range: bytes 100-199/1000`

#### Scenario: A range past the end
- **WHEN** a client asks for a range that starts at or after the object's size
- **THEN** it receives 416 in S3's form

#### Scenario: Conditions on a read
- **WHEN** a GET or HEAD carries `If-Match`, `If-None-Match`, `If-Modified-Since` or `If-Unmodified-Since`
- **THEN** they are weighed in RFC 9110's order on the ETag and `Last-Modified` the cache holds, the object is served if they hold, and the origin answers the read itself, 412 or 304, if they do not

#### Scenario: Several requests on one connection
- **WHEN** a client sends requests back to back on one connection
- **THEN** they are answered one at a time, in order

### Requirement: A hit is sent from the chunk
The system SHALL answer a read whose blocks are in memory by sending the response head and then each block's bytes from its chunk with a zero-copy send, with no copy of the body, no allocation and no hand-off to another thread.

#### Scenario: A hit in memory
- **WHEN** a request's blocks are all in the memory tier
- **THEN** the body is sent from their chunks and no request leaves for the origin

#### Scenario: A hit on disk
- **WHEN** a request's block is in the disk tier
- **THEN** it is read with one direct read into a memory chunk and sent from there, and whether it stays in memory is the policy's decision

#### Scenario: Blocks from three places
- **WHEN** a request spans a block in memory, one on disk and one uncached
- **THEN** the disk read and the fetch start at once, and the bytes go out in order

### Requirement: Requests are verified by the cache
The system SHALL accept a request only if it carries a SigV4 `Authorization` made with an access key of the cache's own table, whose signature the cache recomputes over the request's head and compares in constant time, whose date is within 15 minutes of the cache's clock, and whose key is allowed the origin and prefix for that kind of request; and SHALL reach the origin with the cache's own credentials only.

#### Scenario: A good signature
- **WHEN** a request is signed with a key allowed to read its prefix
- **THEN** it is served

#### Scenario: A bad signature
- **WHEN** the signature does not match, or the key is unknown
- **THEN** the request is refused 403 in S3's form and nothing of the object or its existence is revealed

#### Scenario: Outside the key's prefixes
- **WHEN** a key signs correctly for a prefix it is not allowed
- **THEN** the request is refused 403, whether or not the object is cached

#### Scenario: A stale date
- **WHEN** a correctly signed request is replayed 20 minutes later
- **THEN** it is refused 403

#### Scenario: Keys reread
- **WHEN** a key is removed from the key file
- **THEN** requests signed with it are refused from the cache's next reread, without a restart

#### Scenario: Signing styles not served
- **WHEN** a request is presigned in its query, or its body is `aws-chunked`
- **THEN** it is refused 501 in S3's form

### Requirement: Writes go through to the origin
The system SHALL relay PUT, DELETE, copy and the multipart calls to the origin with the cache's credentials after verifying them as any request, answer the client what the origin answered, and never acknowledge a write the origin has not acknowledged.

#### Scenario: A PUT
- **WHEN** a client PUTs an object whose body fits one block
- **THEN** the origin receives the body, and the client receives the origin's status and ETag

#### Scenario: The body stored becomes the cached object
- **WHEN** a PUT whose body fits one block is acknowledged by the origin with an ETag, under a prefix whose mode caches
- **THEN** the buffer the body was received into and stored from holds the new version's block, with no copy, and the next read of the key is a hit

#### Scenario: A multipart upload in whole blocks
- **WHEN** an upload's parts are each exactly one block, but for the last, and the origin acknowledges its completion
- **THEN** the parts' buffers hold the new version's blocks and the next read is a hit

#### Scenario: A body that cannot be kept
- **WHEN** a write is acknowledged whose body is not laid out in whole blocks, or whose upload held more parts than the cache had room to keep
- **THEN** the write is answered as the origin answered, the path is forgotten, and the next read fills from the origin

#### Scenario: An upload abandoned
- **WHEN** an upload is aborted, or neither completed nor aborted within a period the cache sets
- **THEN** the buffers kept for its parts are released

#### Scenario: A body longer than a block
- **WHEN** a PUT, a part or another call relayed declares a body longer than one block
- **THEN** it is sent on to the origin at once with `Expect: 100-continue`, its body relayed as it arrives a block at a time through at most `serve.stream_chunks` chunks, the client told `100 Continue` only once the origin said it, and nothing of the body kept

#### Scenario: A body longer than a block, refused on its head
- **WHEN** the origin refuses such a call before its body was sent
- **THEN** a client that waited for `100 Continue` is answered as the origin answered before it sends its body, and one that did not is answered so once the rest of its body was read and let go of, its connection kept

#### Scenario: The origin refuses
- **WHEN** the origin answers a write with an error
- **THEN** the client receives that status and error code

#### Scenario: The outcome is unknown
- **WHEN** a relayed write gets no answer from the origin
- **THEN** the client is answered an error it may retry, and is not told the write succeeded

### Requirement: Listing is relayed and remembered
The system SHALL relay a listing to the origin, return its answer, and keep each listed object's ETag and size as the cache's knowledge of that path where the prefix's mode caches.

#### Scenario: List, then read
- **WHEN** a client lists a prefix and then reads a listed object for the first time
- **THEN** the read's first request to the origin is a fetch of a block, not a HEAD

### Requirement: Errors in S3's form
The system SHALL answer every refusal of its own with an S3 XML error body and a fitting status and code, pass an origin's error on with its status and code, and close a connection only on a malformed request or one whose body it will not read.

#### Scenario: A malformed head
- **WHEN** a request's head does not parse or exceeds the head limit
- **THEN** the connection is answered 400 and closed, and no other connection is affected

#### Scenario: Too busy
- **WHEN** the cache has no slot for a request
- **THEN** it answers 503 `SlowDown` at once and keeps the connection

### Requirement: Plain or TLS
The system SHALL serve plain HTTP, and TLS 1.3 when built with the `tls` feature and given a certificate, and SHALL document that a body sent over TLS is sealed into the connection's buffer, which is the one copy on the serving path.

#### Scenario: Over TLS
- **WHEN** a client reads an object over TLS
- **THEN** it receives the same bytes and headers as in the clear

#### Scenario: Built without TLS
- **WHEN** the cache is built without the `tls` feature and told to serve TLS
- **THEN** building it fails with an error naming `tls`

### Requirement: A slow or silent client cannot hold the cache
The system SHALL bound the time a connection may take to send a request's head and to accept a response's bytes, by timers the cache sets, and close a connection that exceeds them, releasing everything held for it.

#### Scenario: A client that stops reading
- **WHEN** a client stops accepting bytes in the middle of a response
- **THEN** its connection is closed at the bound and its chunks are released

#### Scenario: A client that never finishes its head
- **WHEN** a connection sends part of a head and no more
- **THEN** it is closed at the bound

### Requirement: Nothing of an object dropped
The system SHALL relay every end-to-end header of a client's request to the origin, answer the client with the origin's response headers and error documents whole, and serve every header that describes an object as the origin would send it; and where it cannot keep an object's headers whole, it SHALL relay that object uncached rather than trim them.

#### Scenario: Metadata written through the cache
- **WHEN** a client PUTs an object with Content-Type, Cache-Control and user metadata through the cache, and reads it back through the cache
- **THEN** the GET and HEAD carry every one of those headers exactly as a GET and HEAD of the origin do

#### Scenario: Headers too large to keep
- **WHEN** an object's describing headers do not fit the room the cache planned for them
- **THEN** its reads are relayed uncached, each with all of its headers

#### Scenario: An origin's error passed on
- **WHEN** the origin refuses a write, or refuses the cache's own fetch for a read
- **THEN** the client receives the origin's status, headers and error document byte for byte

#### Scenario: A call the cache has no name for
- **WHEN** a client sends a call the cache does not serve itself, such as an object's tags, its ACL, a DeleteObjects or a call on the bucket
- **THEN** it reaches the origin as the client made it, every end-to-end header and its query as written, and the client receives the origin's answer whole

#### Scenario: A read the cache does not serve from its tiers
- **WHEN** a client reads a version, a part or with `response-*` overrides, or with a customer's key, a payer or an expected owner
- **THEN** the read is relayed with all of it, and nothing of it is kept

#### Scenario: An object under a customer's key
- **WHEN** an object written through the cache under a customer's key (SSE-C) is read without that key
- **THEN** the client receives the origin's refusal, never the object

#### Scenario: A relayed write fails
- **WHEN** the origin answers a relayed write with an error, an error inside a 200 among them
- **THEN** the client receives that answer, and the cache has not tried the write again itself

### Requirement: GetPart is relayed as a read in blocks
The cache SHALL treat a `GetPart` (a `GET` of an object with `part`, `partNumber` and `uploadId`) as a read it never keeps: a key allowed to read the object MAY send it, and its answer SHALL be the origin's. The cache SHALL first ask the origin for the part's first byte alone, with every other header of the client's, in place of the HEAD S3 has no form of; a part of a block or less, or an answer that is not that byte, SHALL be sent on whole. A part of more than a block SHALL be relayed a block at a time, each block asked for by range with the part's number and no condition, and a block whose `ETag` is not the first answer's SHALL start the read over before its head went out and close its connection after. A part relayed in blocks SHALL come without a checksum, which S3 gives only with the whole part.

#### Scenario: A key that may only read
- **WHEN** a client signs a `GetPart` with a key allowed only to read the object
- **THEN** the cache relays it and answers with the part, not 403

#### Scenario: A part of more than a block
- **WHEN** a client asks the cache for a part of more than a block, whole or a range of it, while the upload is in progress or after it completed
- **THEN** the answer's status, lines and bytes are the origin's, the part fetched as its first byte and then block by block

#### Scenario: The checksum of a part relayed in blocks
- **WHEN** a client asks with `x-amz-checksum-mode: ENABLED` for a whole part of more than a block
- **THEN** the answer carries the part's bytes and no `x-amz-checksum-crc64nvme`

#### Scenario: A part of a block or less
- **WHEN** a client asks the cache for a part of a block or less, or one the origin refuses
- **THEN** the `GetPart` is sent on whole and answered as the origin answered it

