## 1. OpenSpec, Time, XML Codec, Options & Report Types
- [x] 1.1 Create and validate OpenSpec change `add-s3-object-lock` (`openspec validate add-s3-object-lock --strict`)
- [x] 1.2 Add `iso8601_utc`, `parse_iso8601_utc`, and `add_utc_years` in `crates/longshore_s3/src/time.rs` with unit tests
- [x] 1.3 Widen XML `Scan` / `Tok` / `is_xml_ws` visibility to `pub(crate)` in `crates/longshore_s3/src/multipart/`
- [x] 1.4 Implement `crates/longshore_s3/src/object_lock.rs` (types, strict `Scan`-based parsers, zero-alloc XML writers) and unit tests
- [x] 1.5 Add `Naming::Plain` Object Lock helpers on `Options` in `crates/longshore_s3/src/options.rs` and unit tests
- [x] 1.6 Add `Put::object_lock` and `Answer` Object Lock fields/getters in `crates/longshore_s3/src/report/` and update `Outcome` size assertion
- [x] 1.7 Add Hegel property tests in `crates/longshore_s3/tests/store/object_lock_props.rs`

## 2. SimIo Virtual Clock & In-Tree Server Enforcement
- [x] 2.1 Add `SimIo::advance_ns` and `SimIo::advance_secs` in `crates/longshore_common/src/sim/simio.rs`
- [x] 2.2 Implement `Server` Object Lock configuration, multi-version object storage, request parsing (`Conn`, `ObjectQuery`), enforcement (`COMPLIANCE`, `GOVERNANCE`, `bypass_governance`, legal hold, checksum validation), and `Digest` completeness
- [x] 2.3 Add HTTP server Object Lock semantics tests in `crates/longshore_http_client/tests/http/s3_semantics/object_lock.rs`

## 3. S3 & Client Object Lock Operations & Verification Suites
- [x] 3.1 Wire `Put::object_lock` and `Answer` Object Lock header emission/parsing in `S3` (`s3/head.rs`, `s3/exact.rs`)
- [x] 3.2 Implement `S3` Object Lock operations (`get_object_lock_configuration`, `put_object_lock_configuration`, `get_object_retention`, `put_object_retention`, `get_object_legal_hold`, `put_object_legal_hold`, `erase_version`) and `Digest` updates
- [x] 3.3 Implement high-level `Client` async + blocking Object Lock methods with cache `Route` bypass
- [x] 3.4 Add `alloc_guard` simulation tests, `client` tests, `s3_explore` Object Lock exploration, and `client_model` verification

## 4. Live AWS S3 Verification, Docs & Gate
- [x] 4.1 Add cross-platform live S3 Object Lock verification binary in `crates/longshore-bench/src/bin/object_lock_s3.rs`
- [x] 4.2 Run live AWS S3 Object Lock verification with short-lived retention and full bucket cleanup; record output in `bench/results/`
- [x] 4.3 Update crate documentation (`crates/longshore_s3/README.md`, `crates/longshore/src/lib.rs`)
- [x] 4.4 Pass all workspace checks (`openspec validate`, `license-headers.py --check`, `cargo fmt --check`, `clippy --all-features` / `--no-default-features`, `cargo test --workspace`, `test-model.sh`, `test-explore.sh --mutants`) and submit PR via `no-mistakes`
