## ADDED Requirements

### Requirement: Object Lock XML documents and timestamps
The library SHALL provide `Copy`, allocation-free types for S3 Object Lock modes (`GOVERNANCE`, `COMPLIANCE`), legal hold status (`ON`, `OFF`), object retention (`mode` and UTC `retain_until_secs`), `PutObject` lock options, and bucket Object Lock configuration (`ObjectLockEnabled` and optional default retention in days or years), together with UTC ISO-8601 formatting/parsing, zero-allocation XML writers, and strict XML 1.0 parsers.

#### Scenario: Empty retention element parses as absent retention
- **WHEN** `Retention::parse` reads `<Retention xmlns="http://s3.amazonaws.com/doc/2006-03-01/"/>` or `<Retention></Retention>`
- **THEN** it returns `Ok(None)` without allocating

#### Scenario: Comments and nested tags cannot spoof Object Lock elements
- **WHEN** an Object Lock XML document contains `<Mode>COMPLIANCE</Mode>` inside a comment or nested unrelated element
- **THEN** the parser ignores markup inside comments and non-direct elements and rejects incomplete or duplicate required fields

#### Scenario: Invalid duration or non-Object-Lock root is rejected
- **WHEN** an `ObjectLockConfiguration` XML document specifies `Days` equal to `0`, both `Days` and `Years`, or a root element other than `ObjectLockConfiguration`
- **THEN** parsing returns `Err(ObjectLockError::Malformed)` or `Err(ObjectLockError::NotAnObjectLockDocument)`

#### Scenario: Text inside a known container is rejected
- **WHEN** an `ObjectLockConfiguration` document has text directly inside `Rule` or `DefaultRetention`, outside any leaf element
- **THEN** parsing returns `Err(ObjectLockError::Malformed)`, while text inside an element the parser does not know is passed over

#### Scenario: Retain-until dates past year 9999 are refused
- **WHEN** `Retention::new` or `Options::object_lock_retain_until_date` is given an instant past `9999-12-31T23:59:59Z`
- **THEN** it returns `None` instead of sending a different date

#### Scenario: Fractional retain-until dates round up
- **WHEN** a `RetainUntilDate` or `x-amz-object-lock-retain-until-date` carries a non-zero fraction of a second
- **THEN** it parses to the next whole second, so sending the value back never shortens the retention

### Requirement: Bucket and object lock operations on S3 and Client
The store and the shareable client SHALL provide reported operations for `GetObjectLockConfiguration`, `PutObjectLockConfiguration`, `GetObjectRetention`, `PutObjectRetention` (with optional `versionId` and `bypass_governance`), `GetObjectLegalHold`, `PutObjectLegalHold` (with optional `versionId`), and `erase_version` (with optional `versionId` and `bypass_governance`), as well as `*_with` forms accepting `Options` on `S3`. Every `PUT` Object Lock operation SHALL send `x-amz-checksum-crc64nvme` computed over the XML body unless `Options` already supplies a payload integrity header, and SHALL refuse Google Cloud Storage before sending.

#### Scenario: Bucket Object Lock configuration round trip
- **WHEN** `put_object_lock_configuration` sets `GOVERNANCE` default retention and `get_object_lock_configuration` is called
- **THEN** the store returns status 200 and `ObjectLockConfiguration::parse` recovers the configured mode and duration

#### Scenario: Object retention and legal hold round trip with versionId
- **WHEN** `put_object_retention` and `put_object_legal_hold` update a specific object version and `get_object_retention` / `get_object_legal_hold` query that `versionId`
- **THEN** the returned XML documents reflect the updated retention and legal hold status

#### Scenario: Bypass governance retention on retention update and version erase
- **WHEN** `put_object_retention` or `erase_version` is called with `bypass_governance = true` on a `GOVERNANCE`-locked object version
- **THEN** the request carries and signs `x-amz-bypass-governance-retention: true`

### Requirement: In-tree server and simulator Object Lock enforcement
The in-tree HTTP server (`Server`) and `SimIo` SHALL enforce S3 Object Lock rules deterministically against `Io::unix_secs()`, including virtual clock advancement (`SimIo::advance_ns`, `SimIo::advance_secs`), multi-version object storage when Object Lock is enabled, default retention application, payload checksum verification, `COMPLIANCE` vs `GOVERNANCE` deletion and retention-shortening refusals (`403 AccessDenied`), `x-amz-bypass-governance-retention: true` bypass, and legal hold enforcement, while leaving behavior unchanged when Object Lock is not enabled on the server.

#### Scenario: Version without retention or legal hold
- **WHEN** `GET ?retention` or `GET ?legal-hold` names an object version that has neither
- **THEN** the server answers `404` with code `NoSuchObjectLockConfiguration`, as S3 does, distinct from the bucket-level `ObjectLockConfigurationNotFoundError`

#### Scenario: Active COMPLIANCE lock refuses deletion and retention shortening
- **WHEN** an object version is stored with `COMPLIANCE` retention until `T` and `Io::unix_secs() < T`
- **THEN** deleting that `versionId` or shortening its `RetainUntilDate` fails with `403 AccessDenied` even when `x-amz-bypass-governance-retention: true` is sent

#### Scenario: Legal hold blocks deletion even with governance bypass
- **WHEN** an object version has `LegalHold::On` and `erase_version` is called with `bypass_governance = true`
- **THEN** the server refuses deletion with `403 AccessDenied` until legal hold is set to `OFF`

#### Scenario: Virtual clock advancement expires retention
- **WHEN** `SimIo::advance_secs` advances virtual time past `retain_until` on a `COMPLIANCE`-locked version with legal hold `OFF`
- **THEN** `erase_version` for that `versionId` succeeds with `204 No Content`
