# Change: Read the parts of a multipart upload (GetPart)

## Why
Amazon S3 added `GetPart` on 2026-11-29: a part of a multipart upload can
be read as soon as it is stored, while the upload is still in progress, and
after it completes. A reader can then follow a large object part by part
while it is written, instead of waiting for the whole of it. Issue #71 asks
for it. No caller in this repository needs it yet; it is added because it
is small, sits beside `get`, and longshore's store and client cannot send
the request today.

## What Changes
- `S3::get_part` and `S3::get_part_with` in `longshore_s3`: read part
  `number` of upload `upload` of `key`, or one byte range of it, into a
  caller's buffer, within a limit of attempts and time. Like `get`, they
  end with a report of what the store answered, and decide nothing.
- The report's answer gains the upload's state as the store gave it
  (`x-amz-multipart-upload-status`: in progress or completed), so a caller
  knows whether the part may still be replaced, and whether the upload has
  ended.
- `Client::get_part` on the shareable client, with a lent buffer, as
  `Client::get` is; and `Upload::upload_id`, so that a writer using an
  upload stream can tell a reader which upload to follow.
- The in-tree S3 server answers `GetPart` for uploads in progress and
  completed, so every path is tested on the simulator.
- `longshore_s3_cache` relays another client's `GetPart` as a read it
  does not keep: allowed to a key that may read the object, and, for a
  part of more than a block, a block at a time by range, its first byte
  standing for the HEAD S3 does not have for it.

## Impact
- Affected specs: `reported-operations` (one requirement added),
  `high-level-client` (one requirement added), `cache-serving` (one
  requirement added).
- Affected code: `longshore_s3` (`s3`, `report`, `client`),
  `longshore_http_client`'s test server, `longshore_s3_cache` (`request`,
  `pass`, `carry`).
- First principles: no allocation after setup, the body lands in the
  caller's buffer with no copy, the request is signed over its head only.
- Stores: Amazon S3 general-purpose buckets, for uploads started after
  2026-11-29. Google Cloud Storage has no such call and is refused before
  sending. An S3-compatible store may not have it; what such an answer
  means is documented (see `design.md`). What RustFS answers was not
  checked (task 4.2, dropped).
- Checked against Amazon S3 itself (task 4.1, run by a reviewer of the
  pull request on 2026-12-03; `bench/results/get-part-amazon-s3-us-east-1.md`).
