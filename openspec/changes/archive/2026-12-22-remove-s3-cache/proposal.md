# Change: Remove the experimental S3 cache

## Why
The S3 cache (`longshore_s3_cache`) is buggy and nobody uses it
(carverauto/longshore#105). It was never published and never left the
experimental stage, so it costs CI time and upkeep and gives nothing back.

The last failing Fuzz run (2026-12-18, `cache_equiv`) was one of its bugs: a
relayed HEAD that had waited for a free chunk had its connection closed with
no answer, because `forward_read` did not allow for that state. The bug is in
the cache alone, so it goes with the crate and is not fixed first.

## What Changes
- `crates/longshore_s3_cache` leaves the workspace, with its program
  `longshore-cached`. It was `publish = false` and not re-exported.
- With it go its real-kernel check (`cache_uring`), its seven fuzz targets
  (`cache_*`; the Fuzz workflow takes its list from `fuzz/Cargo.toml`), its
  explorations, deliberate bugs and loom model, its mutation testing, its CI
  jobs and its Kubernetes example (`deploy/cache`).
- `scripts/test-explore.sh --part` takes `explorations` or `mutants`; `rest`
  and `cache` are gone.
- **BREAKING** (`longshore_s3`, `longshore_http_client`; in 0.4.0, used by
  nothing but the cache): what they carried for the cache goes too.
  - Client: `Builder::cache`, `CacheSetup`, `Route`, `Worker::with_route` and
    `Worker::route`, and the modules `shards` and `membership`.
  - Store: `S3::aim`, `cancel`, `is_sent`, `forward`, `feed`, `taken`,
    `continued` and `said_head`, with `Forward`, `Method`, `SaidHead`,
    `SaidBody`, `SaidHeaders`, `Config::head_capture` and
    `with_head_capture`, `Done::sent`, `Options::forwarded`,
    `options::FORWARDED` and `is_forwarded`, the module `sigv4::verify` and
    `time::parse_amz_date`.
  - HTTP client: a request body fed in pieces (`Request::with_body_stream`
    and `body_stream`, `Client::feed`, `taken` and `continued`, `FEED_MOST`),
    and the test server's `Behavior::RefuseOnHead` and `100 Continue`.
  - Kept, as ordinary S3 calls: the `_with` methods that send a caller's own
    headers, `erase_with` and `multipart_abort_with` among them.
- The cache's measurements (`bench/results/cache-*`) go.
- The `cache-*` specifications, and what `high-level-client` and
  `model-checking` say of the cache, are kept for history, each with an
  addendum dated 2026-12-22. Mutation testing of the other crates, which
  `cache-verification` specified, moves to `model-checking`.
- The pending change `verify-s3-cache` is dropped, and `add-s3-object-lock`
  no longer asks for cache routing.

## Impact
- Affected specs: `model-checking` (one requirement added); addenda in
  `cache-cluster`, `cache-consistency`, `cache-filling`, `cache-serving`,
  `cache-storage`, `cache-verification`, `high-level-client` and
  `model-checking`
- Affected code: `crates/longshore_s3_cache` (removed), `crates/longshore_s3`,
  `crates/longshore_http_client`, `crates/longshore-bench`, `fuzz/`,
  `deploy/cache` (removed), `bench/results/`, `scripts/`,
  `.github/workflows/`, `.cargo/mutants.toml`, `docs/`, workspace
  `Cargo.toml` and lock files
