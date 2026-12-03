## ADDED Requirements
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
