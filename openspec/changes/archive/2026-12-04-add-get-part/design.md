## Context

Amazon S3's `GetPart` (announced 2026-11-29; API reference
`API_GetPart`, read 2026-12-02) reads one part of a multipart upload:

```text
GET /{key}?part&partNumber={1..10000}&uploadId={id}
```

- It answers a part, or one byte range of it (`Range`, one range only):
  200 for the whole part, 206 with `Content-Range` for a range.
- It works while the upload is in progress and after it completes. The
  answer's `x-amz-multipart-upload-status` says which: `IN_PROGRESS` (the
  part may still be replaced by an `UploadPart` of the same number) or
  `COMPLETED` (the part is immutable and the whole object exists).
- The answer carries the part's `ETag`, `Content-Length`, the object's
  version id, its encryption headers, and the part's checksums when
  `x-amz-checksum-mode: ENABLED` is sent and the part was stored with one.
- Errors: `NoSuchUpload`, `NoSuchPart` (a part not stored, or a number
  past the last), `NoSuchBucket` (404), `InvalidObjectState` (403).
- Limits: general-purpose buckets only (not directory buckets, Outposts or
  access points); only uploads started after 2026-11-29 00:00 UTC; not
  SSE-C; not for completed objects in Glacier, Deep Archive or
  Intelligent-Tiering; not for uploads completed with non-consecutive part
  numbers. In-progress reads need `s3:GetIncompleteUpload` besides
  `s3:GetObject`.
- Not documented, and checked on Amazon S3 (task 4.1, 2026-12-03,
  `bench/results/get-part-amazon-s3-us-east-1.md`): `If-Match`,
  `If-None-Match` and `versionId` are refused (400 `InvalidArgument`);
  `x-amz-multipart-upload-status` is on every 200 and 206 and on no error;
  a completed part comes without its CRC-64/NVME; the parameters may come
  in any order; an upload id asked for under another key is
  `NoSuchUpload`; an upload completed from parts not numbered in turn is
  405 `UnsupportedOperation` for every part.

`get` (`reported-operations`) already reads an object or a range of it
into a caller's buffer and ends with a report. `GetPart` is the same shape
with two more parameters, the upload and the part, and one more thing to
report, the upload's state.

## Goals / Non-Goals

- Goals: send `GetPart` from the store and the shareable client, with the
  same guarantees as `get` (no allocation, no copy of the body, a limit of
  attempts and time, a report that decides nothing); tell the caller the
  upload's state; let a reader follow an upload a writer is making; test
  every path on the simulator.
- Non-Goals:
  - Caching parts in `longshore_s3_cache`: a part in progress can change,
    and a completed part is named by an upload id the cache does not index.
    The cache relays `GetPart` and keeps nothing of it (below).
  - `ListParts` and `ListMultipartUploads`: a reader that follows an
    upload probes the next part number (below); listing is one more call
    to build, left until probing proves too costly for a real caller.
  - Being told of new parts: S3's `s3:MultipartUpload:PartUploaded` event
    is outside longshore.
  - `GetObject` with `partNumber`: longshore has no call for it, and this
    change adds none.
  - Google Cloud Storage, which has no such call.

## Decisions

- **A reported operation, as `get` is.** `get_part(io, token, key,
  upload, number, range, into, limit)` and `get_part_with(...)` that also
  sends a caller's headers. The outcome is always `Outcome::Report`: a 404
  for a missing upload or part is an answer with status 404, and its code
  (`NoSuchUpload`, `NoSuchPart`) is in `S3::said`, as for any refusal. A
  report keeps every distinction the store made; a mapping to "not found"
  would merge a part not yet stored (ask again later) with an upload that
  does not exist (stop).
  - Alternative: an operation that decides success and returns the bytes
    or nothing, as `fetch` does. Rejected: a reader of an upload in
    progress has to see the status, the state and the `ETag` together to
    decide what to do next, and a caller who wants less can map the report
    in a line.

- **The upload's state is a field of the answer.** `Answer::upload_status`
  is `Some(InProgress)`, `Some(Completed)`, or `None` when the header is
  absent; a value it does not know sets `malformed`, as for every other
  header the answer reads. `Answer` grows by the field; the lanes' cells
  are sized from `Outcome` when the client is built, so nothing changes
  after setup, and a test states the size `Outcome` has so that growth is
  seen in review.

- **A 2xx answer without the state is not taken for a part.** A store
  that does not know `GetPart` may answer the request as something it does
  know: `ListParts` (`GET ?uploadId=`, a 200 with an XML list) or
  `GetObject` with `partNumber` (a 206 of the completed object). Either is
  a 2xx whose bytes are not the part asked for. The documentation of
  `get_part` says: an answer with no `upload_status` was not answered as a
  `GetPart`, and its bytes are not the part. This rests on Amazon S3
  sending the state on every `GetPart` answer, which its documentation
  lists but does not promise; task 4.1 found it on every 200 and 206 and
  on no error, so the rule holds. What RustFS answers was to be checked
  too (task 4.2), and was dropped unrun when the change was archived.

- **How a reader follows an upload.** The writer tells the reader the
  upload id: `Client::upload_begin` returns it, and an upload stream gives
  it through the new `Upload::upload_id` once begun. The reader asks for
  part 1, 2, … in turn, and knows the upload's state only from the parts
  it is answered: a 404 is not documented to carry it. So:
  - `NoSuchPart` after the last part read was answered `IN_PROGRESS` (or
    before any was read): the part is not stored yet, or the upload has
    completed without it. Reading the last part again tells which; until
    then, ask again later.
  - `NoSuchPart` after a part answered `COMPLETED`: the upload has no more
    parts.
  - `NoSuchUpload`: the upload was aborted, or never was. Stop.
  - A part answered `IN_PROGRESS` may still be replaced; a reader that
    needs the final bytes reads it again once the upload is `COMPLETED`
    and compares `ETag`s.
  This is written in the documentation of `get_part`, and tested (task
  3.2).

- **Checksums as `get` has them.** A request for a whole part sends
  `x-amz-checksum-mode: ENABLED`. A 200 whose `x-amz-checksum-crc64nvme`
  is present is checked against the bytes received; a mismatch is retried
  within the limit and reported as `verified: Some(false)` if it persists,
  exactly as a whole-object `get` is. A ranged read is not checked: the
  store's checksum is of the whole part. The client sends a CRC-64/NVME
  with each part when its checksums are on (the default); a part stored
  without one is reported unchecked (`verified: None`). Amazon S3 returns
  a part's CRC-64/NVME while the upload is in progress, even for a part
  sent without one, and none once it is completed (task 4.1): a completed
  part is reported unchecked, never wrongly checked.

- **Retries as `get` has them.** `GetPart` changes nothing, so it is
  retried within the caller's limit like any read. Between two attempts a
  part in progress can be replaced; the report is of the last answer,
  whose `ETag` names the part its bytes came from, so nothing mixes.

- **The request.** The query is `part=&partNumber=N&uploadId=X`, in the
  order SigV4 sorts it, the upload id encoded as for `UploadPart`. Amazon
  S3's examples write `?part&...`; SigV4 signs a key with no value as
  `part=`, and this client already sends `uploads=` that way for
  `CreateMultipartUpload`. Amazon S3 takes `part=` on the wire, and either
  form in any order among the others (task 4.1).

- **No `If-Match` and no version id.** Amazon S3 refuses `If-Match`,
  `If-None-Match` and `versionId` on a `GetPart` with 400
  `InvalidArgument` (task 4.1), and `get_part` takes none of them.
  `get_part_with` sends a caller's request headers, such as
  `x-amz-request-payer` or `x-amz-expected-bucket-owner`; a version id is
  a query parameter and cannot be sent through it.

- **Through a client with a cache.** `Client::get_part` goes to the origin
  directly, as uploads in parts already do: the cache would relay it there
  anyway, and routing it would add a hop and nothing else.

- **Through `longshore_s3_cache`.** Another S3 client's `GetPart` is a
  read: a key allowed to read the object may send it, and nothing of it is
  kept. A part is up to 5 GiB and the cache holds an answer it relays whole
  in one block, so a part is relayed as the cache relays any read it does
  not keep, a block at a time, with two differences, as S3 has no HEAD for
  a `GetPart` and refuses conditions on it. The first request asks for the
  part's first byte alone, with every other header of the client's; its
  answer stands for the HEAD (its size from `Content-Range`, its `ETag`,
  the upload's state and every line that describes the part). A part of a
  block or less, or any answer that is not that byte, is then sent on
  whole and answered as the origin answers it. Each block is then asked
  for by range, with the part's number and no condition, and a block whose
  `ETag` is not the first answer's is of another part: the read starts
  over before its head went out, and its connection closes after.
  - Trade-off: S3 gives a part's checksum only with the whole part, so a
    part of more than a block is relayed without it, and a client that
    asked for it reports the part unchecked. Relaying it whole would cap a
    part at a block (16 MiB at most), below S3's 5 MiB to 5 GiB.
  - Alternative: a HEAD first, as for other reads. Rejected: S3 documents
    no HEAD form of `GetPart`, and the blocks would be fetched with
    `If-Match`, which it refuses.

- **The in-tree server.** It keeps an upload's parts as objects until the
  upload completes, and answers `GetPart` from them while it is in
  progress. To answer for a completed upload it keeps, beside the object,
  the length of each part (at most its fixed number of parts), and serves
  the part's bytes from the object with `COMPLETED`, without a
  CRC-64/NVME. `NoSuchPart`, `NoSuchUpload` (an unknown id, or one asked
  for under another key), a range past the part's end (416), 405 for an
  upload completed from parts not numbered in turn, the parameters in any
  order, and 400 for `If-Match`, `If-None-Match` and `versionId` are
  answered as Amazon S3 does.

## Risks / Trade-offs

- An S3-compatible store that misreads the request → the answer has no
  `upload_status`; the documentation says what that means, a test shows
  it. RustFS's own answer was not recorded (task 4.2, dropped).
- Amazon S3 leaves the state off some answer after all → task 4.1 found
  it on every 200 and 206.
- A part of more than a block through `longshore_s3_cache` comes without
  its checksum → documented; the client reports it unchecked.
- Parts whose checksum is not a CRC-64/NVME → reported, not checked; only
  the checksum this client sends is checked.

## Open Questions

- Answered by task 4.1: `If-Match`, `If-None-Match` and `versionId` are
  refused; a part's CRC-64/NVME comes back in progress and not once
  completed; the upload's state is on every 200 and 206.
- What RustFS answers a `GetPart` (task 4.2): left open, the task dropped
  unrun when the change was archived.
