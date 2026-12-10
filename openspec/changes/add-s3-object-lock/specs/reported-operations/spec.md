## ADDED Requirements

### Requirement: Object Lock headers on put, head, get and Answer
`Put` SHALL accept an `ObjectLock` specification (`Retention` mode and UTC `retain_until_secs`, and/or `LegalHold`) and send `x-amz-object-lock-mode`, `x-amz-object-lock-retain-until-date`, and `x-amz-object-lock-legal-hold` on `put` alongside a payload integrity header (`Checksum::Compute` CRC-64/NVME default, `Checksum::Provided`, `Checksum::Sha256`, or a checksum/`Content-MD5` in `Options`, without cryptographic body hashing inside `longshore`). `Answer` SHALL surface `x-amz-object-lock-mode`, `x-amz-object-lock-retain-until-date`, and `x-amz-object-lock-legal-hold` returned by `head` and `get` without fabricating absent headers, marking `malformed` if a present Object Lock response header is invalid.

#### Scenario: Put with Object Lock headers and default CRC-64/NVME checksum
- **WHEN** `put` is called with `Put::default().with_object_lock(...)`
- **THEN** the signed request carries `x-amz-object-lock-*` headers and `x-amz-checksum-crc64nvme`, and `Put`'s `Answer` does not fabricate Object Lock response headers the store did not return

#### Scenario: Head and get surface returned Object Lock headers without fabrication
- **WHEN** `head` or `get` reads an object stored with `COMPLIANCE` retention and no legal hold
- **THEN** `Answer::object_lock_mode()` is `Some(ObjectLockMode::Compliance)`, `Answer::object_lock_retain_until()` is `Some(ts)`, and `Answer::object_lock_legal_hold()` is `None`

#### Scenario: Malformed Object Lock response header flagged
- **WHEN** a store answers `head` or `get` with an unparseable `x-amz-object-lock-mode` or `x-amz-object-lock-retain-until-date`
- **THEN** the corresponding `Answer` field is `None` and `Answer::malformed()` is `true`
