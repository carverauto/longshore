## ADDED Requirements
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
