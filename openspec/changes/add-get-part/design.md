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
- Not documented: whether `If-Match` and the other conditions, or a
  `versionId`, are honoured; whether `x-amz-multipart-upload-status` is on
  every answer.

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
    The cache relays `GetPart` whole, which a test pins.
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
  lists but does not promise; task 4.1 checks it, and if it does not hold
  the rule is replaced before the change is archived. What RustFS answers
  is checked too (task 4.2), as the one S3-compatible store this project
  runs.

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
  without one is reported unchecked (`verified: None`).

- **Retries as `get` has them.** `GetPart` changes nothing, so it is
  retried within the caller's limit like any read. Between two attempts a
  part in progress can be replaced; the report is of the last answer,
  whose `ETag` names the part its bytes came from, so nothing mixes.

- **The request.** The query is `part=&partNumber=N&uploadId=X`, in the
  order SigV4 sorts it, the upload id encoded as for `UploadPart`. Amazon
  S3's examples write `?part&...`; SigV4 signs a key with no value as
  `part=`, and this client already sends `uploads=` that way for
  `CreateMultipartUpload`. Whether Amazon S3 takes `part=` on the wire is
  checked on it (task 4.1); if not, the bare form is sent and signed as
  `part=`.

- **No `If-Match` and no version id of its own.** Neither is documented
  for `GetPart`. `get_part` takes neither; a caller who wants to try one
  sends it through `get_part_with`, and the store's answer says what it
  did. Task 4.1 tries both and writes down what Amazon S3 does.

- **Through a client with a cache.** `Client::get_part` goes to the origin
  directly, as uploads in parts already do: the cache would relay it there
  anyway, and routing it would add a hop and nothing else.

- **The in-tree server.** It keeps an upload's parts as objects until the
  upload completes, and answers `GetPart` from them while it is in
  progress. To answer for a completed upload it keeps, beside the object,
  the length of each part (at most its fixed number of parts), and serves
  the part's bytes from the object with `COMPLETED`. `NoSuchPart`,
  `NoSuchUpload` and a range past the part's end (416) are answered as
  Amazon S3 does.

## Risks / Trade-offs

- An S3-compatible store that misreads the request → the answer has no
  `upload_status`; the documentation says what that means, a test shows
  it, and RustFS's own answer is recorded.
- Amazon S3 leaves the state off some answer after all → found by task
  4.1 before the change is archived, and the rule above replaced.
- Parts whose checksum is not a CRC-64/NVME → reported, not checked; only
  the checksum this client sends is checked.

## Open Questions

- Does `GetPart` honour `If-Match` and `versionId`? (task 4.1)
- Does Amazon S3 return a part's CRC-64/NVME when the upload asked for a
  full-object checksum? If not, a whole part is reported unchecked, never
  wrongly checked. (task 4.1)
- Is the upload's state on every `GetPart` answer? (task 4.1)
