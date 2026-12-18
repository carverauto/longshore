## Context
ServiceRadar Integrity needs S3 Object Lock support in `longshore` for fail-closed bucket verification (`GetObjectLockConfiguration`), WORM object writes (`PutObject` with mode/retain-until-date/legal-hold), retention/legal-hold management (`PutObjectRetention`, `PutObjectLegalHold`, `GetObjectRetention`, `GetObjectLegalHold`, `erase_version`), and deterministic simulation in `longshore`'s in-tree HTTP store without MinIO.

All changes must preserve `longshore`'s First Principles: single-threaded `Io` loop, zero post-setup data-path heap allocations (`alloc_guard`), zero-copy lent buffers, no cryptographic body hashing inside `longshore`, and identical protocol behavior across `UringIo`/`PosixIo` and `SimIo`.

## Goals / Non-Goals
- Goals:
  - Support `x-amz-object-lock-*` headers on `Put`, `head`, `get`, and `Answer` without fabricating absent response headers.
  - Support all Object Lock bucket and object subresource operations (`GetObjectLockConfiguration`, `PutObjectLockConfiguration`, `GetObjectRetention`, `PutObjectRetention`, `GetObjectLegalHold`, `PutObjectLegalHold`, `erase_version` with `bypass_governance`) on both low-level `S3` and high-level `Client`.
  - Enforce Object Lock semantics in `longshore_http_client::server::Server` and allow advancing virtual time in `SimIo`.
  - Verify with `alloc_guard`, `hegeltest`, `loom`, `ultrastate_sweep`, and a live AWS S3 run with short-lived retention and complete bucket cleanup.
- Non-Goals:
  - Computing MD5 or SHA-256 over request bodies inside `longshore`.
  - Changing Google Cloud Storage behavior (GCS does not speak S3 Object Lock XML/headers and refuses R2 operations with `SubmitError::Unsupported`).
  - Cache-tier storage of Object Lock configurations or WORM-locked writes (Object Lock operations and lock-carrying `put` requests bypass cache shards directly to origin; key-mutating Object Lock operations invalidate the key's cache owner via `?x-longshore-notice`).

## Decisions
- **Checksum compliance without cryptographic body hashing**:
  - S3 requires a payload integrity header (`Content-MD5` or `x-amz-checksum-*`) on `PutObject` with Object Lock headers as well as on `PutObjectLockConfiguration`, `PutObjectRetention`, and `PutObjectLegalHold`.
  - `Put::default()` already uses `Checksum::Compute`, which computes non-cryptographic CRC-64/NVME (`x-amz-checksum-crc64nvme`). Callers may also supply `Checksum::Provided(u64)`, `Checksum::Sha256([u8; 32])`, or `Content-MD5` / `x-amz-checksum-*` via `Options`.
  - `S3::put` / `put_with` does not silently override an explicit `Checksum::None`; callers testing S3 refusal receive `400 InvalidRequest` faithfully in `Report`.
  - `PutObjectLockConfiguration`, `PutObjectRetention`, and `PutObjectLegalHold` follow `S3::erase_many_with`: `S3` computes CRC-64/NVME over the lent XML body unless `Options` already carries a checksum or `Content-MD5`.
- **Inclusion of optional R2 scope**:
  - Include `GetObjectRetention`, `GetObjectLegalHold`, `PutObjectLockConfiguration`, and `x-amz-bypass-governance-retention` alongside the core R2 operations. Together they enable fail-closed round-trip verification, self-contained test bucket setup, and safe `GOVERNANCE` cleanup.
- **`Put` and `Answer` layout (`Outcome` size)**:
  - `Put` gains `object_lock: ObjectLock` (`Copy`, `Default`).
  - `Answer` gains `object_lock_mode: Option<ObjectLockMode>`, `object_lock_retain_until: Option<u64>`, and `object_lock_legal_hold: Option<LegalHold>`, increasing `Outcome` size by 16 bytes (verified by `report::tests::an_outcome_is_as_large_as_stated`) while keeping all types `Copy` and allocation-free.
- **Strict XML parsing and zero-allocation serialization**:
  - Reuse the existing `multipart::answer::scan::Scan` XML 1.0 scanner (widened to `pub(crate)`) so comments, processing instructions, and nested elements cannot spoof Object Lock tags.
  - All XML writers format into caller/lent `&mut [u8]` buffers with `xmlns="http://s3.amazonaws.com/doc/2006-03-01/"`.
- **In-tree `Server` multi-versioning & virtual clock**:
  - When `Server` has Object Lock disabled (`object_lock: None`), existing `PUT`/`GET`/`HEAD`/`DELETE` behavior (including `versions.rs` and `s3_relay.rs`) is preserved untouched.
  - When Object Lock is enabled (`object_lock: Some(...)`), `Server` enables versioning and allocates fresh `Object` slots (`sim-vN`) on `PUT`, `CopyObject`, `CompleteMultipartUpload`, and delete markers rather than overwriting locked versions in place.
  - `SimIo::advance_ns` and `SimIo::advance_secs` advance virtual wall time deterministically so tests can cross `retain_until` expiry without busy-looping ticks.

## Risks / Trade-offs
- **Live AWS S3 irreversibility on long `COMPLIANCE` retention** → Mitigation: live tests strictly use short-lived (~45s) per-object `COMPLIANCE` retention or `GOVERNANCE` with `x-amz-bypass-governance-retention: true`, never configure long bucket-level default `COMPLIANCE` retention, and unconditionally clean up all versions/delete-markers and delete the temporary bucket on exit.
- **Fixed `Server` object slot table capacity** → Mitigation: multi-versioning only allocates new slots per version when `object_lock` is enabled and returns `507 Insufficient Storage` cleanly if exhausted.
