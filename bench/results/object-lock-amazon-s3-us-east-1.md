# Object Lock on Amazon S3 (`add-s3-object-lock`)

Run 2026-12-09 with `cargo run -p longshore-bench --features longshore/aws-lc --bin object_lock_s3`
on branch `add-s3-object-lock`, once. Every line printed by the run is in
`object-lock-amazon-s3-us-east-1.txt`. This run checks S3 Object Lock protocol
semantics and checksum interoperability; it does not measure throughput.

## Conditions

- Client: macOS `kqueue` portable backend via `longshore::client::Client`
  with `aws-lc` TLS 1.3 (`Budget::once`, 4,096-byte test payload).
- Store: short-lived S3 bucket `longshore-ol-verify-1796803770-45869` in
  `us-east-1` (`s3.us-east-1.amazonaws.com`, virtual-hosted style, HTTPS on port
  443), created with `--object-lock-enabled-for-bucket` and deleted at the end
  of the run.
- Credentials: temporary session credentials obtained at runtime via `aws
  configure export-credentials`.

## Step-by-Step Results (`50 passed, 0 failed`)

| Step | Asked | Answer |
|---|---|---|
| 1 | `get_object_lock_configuration` on fresh bucket | 200 (184-byte XML), `ObjectLockEnabled: Enabled`, no default retention |
| 2 | `put_object_lock_configuration` (`GOVERNANCE`, 1 day) with CRC-64/NVME | 200; readback matches `DefaultRetention { mode: Governance, period: Days(1) }` |
| 2 | `put` without explicit lock headers | 200, `versionId` returned, `Answer` lock fields all `None` (no fabrication) |
| 2 | `head` and `get_object_retention` on default-retention object | 200, inherited `GOVERNANCE` + `retain_until` (`+1d`) |
| 2 | `put_object_lock_configuration` without `<Rule>` | 200, bucket default retention cleared |
| 2 | `erase_version` (`bypass_governance = false`, then `true`) | 403 without bypass; 204 with `bypass_governance = true` |
| 3 | `put` `COMPLIANCE` (`now + 45s`) with `Checksum::Compute` (CRC-64/NVME) | 200, `x-amz-checksum-crc64nvme` returned, `Answer` lock fields `None` |
| 3 | `head` and `get` on CRC-64/NVME `COMPLIANCE` object | 200, `COMPLIANCE` + exact `retain_until_secs`, `legal_hold = None`, 4,096 bytes match |
| 3 | `put` `COMPLIANCE` (`now + 45s`) with caller `Checksum::Sha256` | 200, `x-amz-checksum-sha256` matches, `Answer` lock fields `None` |
| 3 | `head` and `get` on SHA-256 `COMPLIANCE` object | 200, `COMPLIANCE` + exact `retain_until_secs`, `sha256` and 4,096 bytes match |
| 4 | `erase_version` on active `COMPLIANCE` (`bypass_governance` `false` and `true`) | 403 refused in both cases |
| 4 | `put_object_retention` on active `COMPLIANCE` (shorten, switch to `GOVERNANCE`, or clear, with `bypass_governance = true`) | 403 refused in all three cases |
| 5 | `put` `GOVERNANCE` (`now + 300s`) + `LegalHold::On` | 200, `Answer` lock fields `None`; `head` + `get_object_legal_hold` confirm `GOVERNANCE` + `On` |
| 5 | `erase_version` with `bypass_governance = true` while `LegalHold::On` | 403 refused (`LegalHold::On` blocks governance bypass) |
| 5 | `put_object_legal_hold(Off)` + `get_object_legal_hold` + `erase_version(bypass = true)` | 200, `Off` confirmed, then 204 deleted |
| 5b | `put` `GOVERNANCE` (`now + 300s`), clear retention (`bypass = false` then `true`), `erase_version(bypass = false)` | 403 without bypass, 200 with bypass, then 204 deleted |
| 6 | Wait 46s until `COMPLIANCE` expiry, then `erase_version` on both objects | 204 deleted for both `compliance-crc64` and `compliance-sha256` |
| Cleanup | `delete-bucket` + `list-buckets` verification | Bucket `longshore-ol-verify-1796803770-45869` deleted; zero `longshore-ol-verify-*` buckets remain |

## Reading it

- **AWS S3 accepts `x-amz-checksum-crc64nvme` without `Content-MD5` across Object Lock operations.** `PutObject` (`Checksum::Compute`), `PutObjectLockConfiguration`, `PutObjectRetention`, and `PutObjectLegalHold` all succeeded (`200`) sending CRC-64/NVME with `UNSIGNED-PAYLOAD`, confirming `longshore` needs zero cryptographic body hashing for S3 Object Lock. Caller-precomputed `Checksum::Sha256` also succeeded (`200`) and came back on `put`, `head`, and `get`.
- **No Object Lock headers are fabricated on `Put` answers.** AWS S3 does not echo `x-amz-object-lock-*` headers in `PutObject` responses, and `Answer` accurately reports `None` on every `put` while surfacing exact `ObjectLockMode`, `retain_until` Unix seconds, and `LegalHold` on `head` and `get`.
- **`COMPLIANCE` vs `GOVERNANCE` and `LegalHold` enforcement match the specification.** Active `COMPLIANCE` refused deletion, retention shortening, mode switching, and retention clearing even with `x-amz-bypass-governance-retention: true`, and became deletable immediately after its ~45s retention timestamp elapsed. `LegalHold::On` blocked deletion even under `GOVERNANCE` with `bypass_governance = true` until cleared via `PutObjectLegalHold(Off)`.
- **No resources were left behind.** All test versions and delete markers were removed and the temporary bucket was deleted immediately after the run, verified via `aws s3api list-buckets`.
