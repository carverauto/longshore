## ADDED Requirements
### Requirement: Reading a part through the client
The shareable client SHALL provide `get_part`, which reads a part of a
multipart upload, or one byte range of it, into a lent buffer within a
budget of attempts and time, and returns the store's report and the buffer
as `get` does. It SHALL go to the origin even on a client that reads
through a cache. An upload stream SHALL give its upload id once begun, so
that a writer can tell a reader which upload to follow.

#### Scenario: Following an upload part by part
- **WHEN** one thread uploads an object through an upload stream, hands its upload id to another thread, and the other calls `get_part` for parts 1, 2, … in turn
- **THEN** each stored part is answered with its bytes and the upload in progress, a part not stored yet is answered `NoSuchPart`, and once the upload is completed every part is answered with the upload completed and the number after the last with `NoSuchPart`

#### Scenario: An upload aborted while followed
- **WHEN** the writer aborts the upload while a reader follows it
- **THEN** the reader's next `get_part` is answered `NoSuchUpload`

#### Scenario: Not routed through a cache
- **WHEN** a client built with a cache calls `get_part`
- **THEN** the request goes to the origin and no shard of the cache receives it
