# GetPart on Amazon S3 (add-get-part, task 4.1)

Run by a reviewer of pull request #74 on 2026-12-03, against a
general-purpose bucket in `us-east-1`, with the pull request's
`longshore_s3::client::Client` and with raw SigV4 HTTPS probes. Reported in
the pull request's comments; recorded here as reported.

## Reads through `longshore_s3`

| Case | Status | `upload_status` | `crc64` / `verified` | Notes |
|---|---|---|---|---|
| In-progress whole part (5 MiB, `FULL_OBJECT`) | 200 | `InProgress` | some / `Some(true)` | bytes match, `ETag`, `AES256` |
| In-progress range `100..=199` | 206 | `InProgress` | none / `None` | `Content-Range 100-199/5242880`, bytes match |
| In-progress range past the end | 416 | none | none / `None` | `InvalidRange` |
| In-progress part not stored | 404 | none | none / `None` | `NoSuchPart` |
| In-progress part replaced (part 1 again) | 200 | `InProgress` | some / `Some(true)` | new `ETag` and CRC-64/NVME, new bytes match |
| Completed parts 1 (5 MiB) and 2 (2 KiB), whole | 200 | `Completed` | none / `None` | bytes match; no CRC-64/NVME once completed |
| Completed range `10..=29` of part 2 | 206 | `Completed` | none / `None` | `Content-Range 10-29/2048`, bytes match |
| Completed range past the end | 416 | none | none / `None` | `InvalidRange` |
| Completed, past the last part (3) | 404 | none | none / `None` | `NoSuchPart` |
| Aborted upload | 404 | none | none / `None` | 200 `InProgress` before the abort, `NoSuchUpload` after |
| `Upload::upload_id()` followed while streaming | 404, 200, 200 | -, `InProgress`, `Completed` | `Some(true)` in progress, `None` completed | `None` before the first part, `Some(id)` after; bytes match |
| Completed from parts 1 and 3 (not consecutive) | 405 | none | none / `None` | `UnsupportedOperation` for parts 1, 2 and 3 |

## Answers to the task's questions

- Query form: S3 takes `?part&partNumber=1&uploadId=X`,
  `?part=&partNumber=1&uploadId=X` (what `longshore_s3` sends), the
  parameters reordered (`?uploadId=X&partNumber=1&part`), and
  `&x-id=GetPart` after them.
- `x-amz-multipart-upload-status` is on every 200 and 206 (`IN_PROGRESS`,
  `COMPLETED`) and on no error (404 `NoSuchPart`, 404 `NoSuchUpload`, 416
  `InvalidRange`, 405 `UnsupportedOperation`, 400 `InvalidArgument`). The
  rule that a 2xx without it was not answered as a `GetPart` holds.
- `If-Match`, `If-None-Match` and `versionId` are refused with 400
  `InvalidArgument`, in progress and completed, matching or not:
  `if-match header is not supported for this operation.`,
  `if-none-match header is not supported for this operation.`,
  `versionId query parameter is not supported for this operation.` On a
  versioned bucket whose key was overwritten by a version `v2`, a
  `GetPart` of `v1`'s upload (no `versionId`) is answered 200 `COMPLETED`
  with `x-amz-version-id: <v1>`.
- A part's CRC-64/NVME: in progress, S3 returns
  `x-amz-checksum-crc64nvme` on a whole part (even when the part was sent
  without one), and it is checked (`Some(true)`). Once completed, with a
  `FULL_OBJECT` CRC-64/NVME or with checksums off, S3 returns none, even
  with `x-amz-checksum-mode: ENABLED`: reported unchecked (`None`), never
  wrongly. With `COMPOSITE` (tried with SHA-256), S3 returns
  `x-amz-checksum-sha256` in progress and completed.
- An upload id in progress asked for under another key: 404
  `NoSuchUpload`.

The in-tree server was brought in line with each of these (no
CRC-64/NVME on a completed part, 405 for parts not numbered in turn,
`NoSuchUpload` under another key, the parameters in any order, the
conditions and `versionId` refused).
