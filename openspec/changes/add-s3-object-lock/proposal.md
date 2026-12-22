# Change: Add S3 Object Lock support

## Why
ServiceRadar Integrity requires WORM (Write-Once-Read-Many) object storage backed by S3 Object Lock (`COMPLIANCE` and `GOVERNANCE` modes, `retain-until-date`, legal holds, and fail-closed bucket Object Lock configuration verification) as well as deterministic offline verification in `longshore`'s in-tree simulator without relying on external MinIO instances in CI.

## What Changes
- **Object Lock headers on `put`, `head`, `get`, and `Answer`**:
  - Add `ObjectLock`, `Retention`, `ObjectLockMode` (`Governance`, `Compliance`), and `LegalHold` (`On`, `Off`) types to `longshore_s3::object_lock` and `Put::with_object_lock`.
  - Send and SigV4-sign `x-amz-object-lock-mode`, `x-amz-object-lock-retain-until-date`, and `x-amz-object-lock-legal-hold` on `put`, compatible with S3's payload checksum requirement (`Checksum::Compute` CRC-64/NVME default, `Checksum::Provided`, `Checksum::Sha256`, or `Options` checksum/Content-MD5) without cryptographic body hashing inside `longshore`.
  - Surface `x-amz-object-lock-mode`, `x-amz-object-lock-retain-until-date`, and `x-amz-object-lock-legal-hold` on `Answer` from `head` and `get` responses without fabricating absent headers.
  - Add `Options` `Naming::Plain` helpers (`bypass_governance_retention`, `object_lock_mode`, `object_lock_retain_until_date`, `object_lock_legal_hold`) and UTC ISO-8601 helpers in `longshore_s3::time`.
- **Bucket and object lock operations (`S3` and `Client`)**:
  - Support `GetObjectLockConfiguration` (`GET /?object-lock`), `PutObjectLockConfiguration` (`PUT /?object-lock`), `GetObjectRetention` (`GET /<key>?retention`), `PutObjectRetention` (`PUT /<key>?retention` with `bypass_governance`), `GetObjectLegalHold` (`GET /<key>?legal-hold`), `PutObjectLegalHold` (`PUT /<key>?legal-hold`), and `erase_version` (`DELETE /<key>` with optional `versionId` and `bypass_governance`).
  - Provide zero-allocation XML builders and strict `Scan`-based XML 1.0 parsers for Object Lock configuration, retention (including empty `<Retention/>`), and legal hold documents.
  - Bypass cache routing for Object Lock operations and Object-Lock-carrying `Put` requests so WORM operations hit origin directly, notifying the key's cache owner (`?x-longshore-notice`) on key-mutating operations. (Built, then removed with the S3 cache on 2026-12-22, change `remove-s3-cache`.)
- **In-tree `Server` and `SimIo` enforcement**:
  - Add virtual wall clock advancement (`SimIo::advance_ns`, `SimIo::advance_secs`) for deterministic retention expiry testing.
  - Enforce Object Lock semantics in `longshore_http_client::server::Server`: multi-version object storage when Object Lock is enabled, default retention inheritance, checksum requirement (`400 InvalidRequest` / `400 BadDigest`), `COMPLIANCE` vs `GOVERNANCE` deletion and retention shortening refusal (`403 AccessDenied`), `x-amz-bypass-governance-retention: true` handling, and legal hold enforcement.

## Impact
- Affected specs: `object-lock` (new), `reported-operations` (delta), `high-level-client` (delta).
- Affected crates: `longshore_s3`, `longshore_http_client`, `longshore_common`, `longshore`, `longshore-bench`.
- First principles: preserves single-threaded `Io`, zero data-path allocations (`alloc_guard::sealed`), zero-copy lent buffers, no cryptographic body hashing in `longshore`, and identical execution on kernel `Io` and `SimIo`.
- Live verification: verified against an AWS S3 Object Lock bucket using short-lived retention and immediate full cleanup, recorded in `bench/results/`.
