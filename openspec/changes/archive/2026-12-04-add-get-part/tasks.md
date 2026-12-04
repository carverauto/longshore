## 1. The store
- [x] 1.1 `Answer::upload_status` (`InProgress`, `Completed`; a value not known sets `malformed`), read from `x-amz-multipart-upload-status`; a test stating the size of `Outcome`
- [x] 1.2 `S3::get_part` and `S3::get_part_with`: the request (`part=&partNumber=N&uploadId=X`, `Range`, `x-amz-checksum-mode` for a whole part), refusals before sending (part number, range, Google Cloud Storage), the report as `get` has it
- [x] 1.3 A whole part's CRC-64/NVME checked against the bytes received, a mismatch retried within the limit
- [x] 1.4 Simulation tests: in progress, completed, a range, a range past the part's end (416), `NoSuchPart` and `NoSuchUpload` told apart, a store that answers without the state (a `ListParts`-like 200), damaged bytes, resets and short reads within the limit, a deadline; and under the allocation guard

## 2. The in-tree server
- [x] 2.1 `GetPart` for an upload in progress, from its stored parts: 200, 206 for a range, 416 past the end, the part's `ETag`, `IN_PROGRESS`, `NoSuchPart`, `NoSuchUpload`
- [x] 2.2 The lengths of a completed upload's parts kept beside its object, and `GetPart` answered from the object with `COMPLETED`

## 3. The client
- [x] 3.1 `Client::get_part` with a lent buffer and a budget; through a client with a cache it goes to the origin. `Upload::upload_id` once the stream has begun
- [x] 3.2 Tests: an upload stream written while a reader follows it part by part with its upload id, two callers on one lane driven in the simulator (not stored yet, stored, past the last once completed, aborted); a client with a cache sending nothing to its shard
- [x] 3.3 `longshore_s3_cache`: a `GetPart` is a read (allowed to a key that may only read) never served from the cache; a part of a block or less relayed whole, one of more a block at a time (its first byte for a HEAD, blocks by range without conditions, checked by `ETag`), in progress and completed, whole and ranged; tests of each

## 4. Real stores
- [x] 4.1 Amazon S3, a general-purpose bucket, an upload started after 2026-11-29 (needs an AWS account): parts read in progress and completed, a range, `NoSuchPart`; whether the upload's state is on every answer; which query form is taken (`part=` or `part`); whether `If-Match` and `versionId` are honoured; whether a part's CRC-64/NVME comes back after a full-object checksum was asked for. Recorded in `bench/results/`. The change is archived only after this. Run by a reviewer of pull request #74 on 2026-12-03 (`bench/results/get-part-amazon-s3-us-east-1.md`); the in-tree server brought in line with what it found
- [x] 4.2 ~~RustFS (`deploy/cache/origin.yaml`): what it answers a `GetPart`, recorded beside 4.1~~ Dropped on 2026-12-04, not run: the change is archived on Amazon S3's answers (4.1) alone, and what an answer without the upload's state means is documented

## 5. Documentation and checks
- [x] 5.1 `docs/client.md` and the module documentation: the call, the upload's state, what an answer without it means, and how a reader follows an upload
- [x] 5.2 fmt, clippy with every feature set, tests, docs, license headers; the S3 store's exploration still passes on macOS and in the Linux container
