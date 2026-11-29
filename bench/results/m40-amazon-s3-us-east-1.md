# M40: `put`, `head` and `get`, a wrong CRC-64, and the dual-stack endpoint, against Amazon S3

Run 2026-11-29 with `openspec/notes/amazon-s3-runs.sh` at commit `3870b9b`,
once. Every line the programs printed is in `m40-amazon-s3-us-east-1.txt`.
This run checks how S3 behaves. It does not measure throughput.

## Conditions

- Client: one `c8g.4xlarge` (Graviton4, AArch64) in us-east-1a, Ubuntu
  24.04, Linux `7.0.0-1018-aws`, `RLIMIT_MEMLOCK` unlimited. Its VPC and
  subnet had an Amazon-provided IPv6 range, and the instance had one global
  IPv6 address and one public IPv4 address.
- Store: a general-purpose S3 bucket in us-east-1 with no versioning,
  created for the run and deleted after it. The bucket name was in the host
  name.
- Keys: the instance role's temporary keys, limited to that bucket. See the
  next section for what the role allowed.

## The keys could list the bucket

`amazon-s3-runs.md` asked for keys that can put, get, head and delete
objects and nothing else. The role used here could also:

- **list the bucket** (`s3:ListBucket` on the bucket), and
- abort multipart uploads and list their parts (`s3:AbortMultipartUpload`,
  `s3:ListMultipartUploadParts` on its objects). No program here starts a
  multipart upload, so these two were not used.

Listing was granted on purpose. S3 answers 404 for a missing key only to a
caller allowed to list the bucket. Any other caller gets 403. The
self-test's last step reads the object after erasing it and expects
`NotFound`, and with the note's keys it would most likely have failed with
a 403. That was not tried. Every 404 behind a `NotFound` in this record
(the self-test's fetch after erase, and the fetch after `s3_uring badcrc`)
depends on this permission. None of the other answers do: no other request
names a missing key. The note now lists the permission.
- curl 8.5.0 for the signed PUT with a wrong checksum.

## `exact_s3` over HTTPS, `s3.us-east-1.amazonaws.com`, IPv4

Each operation was one request (`Budget::once`), with 300,000 bytes per
object.

| Asked | Answer |
|---|---|
| `put`, only if absent, encryption asked for, SHA-256 | 200, `ETag`, encryption `AES256`, SHA-256 returned and matches |
| `put`, only if absent, SHA-256, no encryption asked for | 200, `ETag`, encryption `AES256`, SHA-256 returned and matches |
| `put`, only if absent, encryption asked for, CRC-64 | 200, `ETag`, encryption `AES256`, CRC-64 `knYNEWpmwCs=` returned |
| `put`, only if absent, CRC-64 | 200, `ETag`, encryption `AES256`, CRC-64 `knYNEWpmwCs=` returned |
| The first `put` again | 412 |
| `head` with the returned `ETag` | 200, length 300000, same `ETag`, encryption `AES256`, SHA-256 matches |
| `head` with another `ETag` | 412 |
| `get` with the returned `ETag` | 200, 300,000 bytes, equal to the bytes written, SHA-256 matches |
| `get` of bytes 1000 to 1999 with the returned `ETag` | 206, `Content-Range: bytes 1000-1999/300000`, equal to those bytes, no checksum |
| `get` with another `ETag` | 412, and a 328-byte error document as the body |
| `put` with the SHA-256 of other bytes | **400. Refused** |
| `put` after its deadline | Not sent |

Every answer carried a request id. No answer carried a version id. The
program ended `ok exact_s3` and erased the five keys it wrote.

## A wrong CRC-64/NVME

| Program | Result |
|---|---|
| `s3_uring badcrc` (HTTPS) | `Fatal(RetriesExhausted)` after 4 attempts. A fetch afterwards gives `NotFound`. `checksum_enforced=true` |
| One signed PUT with curl, `x-amz-checksum-crc64nvme: AAAAAAAAAAA=` | `400 Bad Request`, `<Code>BadDigest</Code>`, message "The CRC64NVME you specified did not match the calculated checksum." The DELETE afterwards gave 204 |

## `s3_uring selftest`, `s3.dualstack.us-east-1.amazonaws.com`

| `S3_FAMILY` | Plain HTTP | HTTPS |
|---|---|---|
| `6` (AAAA records only) | passed | passed |
| `prefer6` (both, IPv6 first) | passed | passed |
| `4` (A records only) | passed | passed |

In all six runs, every operation finished on its first attempt, with
`bytes_match=true range_match=true allocation_sealed=true` and one
connection. Each run took 554 to 649 ms. That includes connecting, an
8 MiB store, a fetch and erasing. One run per cell is not enough to compare
the families.

## Reading it

- **S3 checks the checksum sent with a write and refuses a wrong one.** A
  SHA-256 of other bytes gave 400. A wrong CRC-64/NVME gave 400 with
  `BadDigest`, which is the code the client already assumed. The client
  classed it as damage in transit, retried, gave up after four attempts,
  and stored nothing. Linode stored the write with the wrong SHA-256
  (milestone 24). Ceph stored both wrong writes, and RustFS refused both,
  also with `BadDigest` (milestone 27).
- **S3 returns the checksum it was given.** The SHA-256 came back from
  `put`, `head` and a whole-object `get`, and matched. The CRC-64 came back
  from `put`. A ranged `get` returns no checksum, as expected.
- **Every object is encrypted, asked or not.** All four writes came back
  `AES256`, because S3 now encrypts with SSE-S3 by default.
- **`If-None-Match: *` and `If-Match` work** on `put`, `head` and `get`.
- **The `ETag` is the same for all four writes** of the same bytes, whatever
  the encryption or checksum.
- **The store works over IPv6 through the dual-stack endpoint**, with the
  IPv6-only setting, with IPv6 first, and over IPv4 for comparison, both
  plain and over TLS.

## What this does not tell us

- Whether the client retries on a SHA-256 mismatch: `exact_s3` sends one
  request, and `s3_uring badcrc` tests only the CRC-64.
- A bucket with versioning, other regions, S3 Express One Zone, or access
  points.
- Whether `prefer6` would fall back to IPv4 against a real store whose IPv6
  path fails. Here IPv6 worked, so the fallback was not exercised.
- Repeatability: one run per cell, from one instance.
