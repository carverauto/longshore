## 1. Removal
- [x] 1.1 Find the cause of the last Fuzz failure (`cache_equiv`), and that it is in the cache alone
- [x] 1.2 Remove the crate, `cache_uring`, the `cache_*` fuzz targets, `deploy/cache` and `verify-s3-cache`
- [x] 1.3 Drop the cache from the workspace, both lock files, `scripts/`, the workflows and `.cargo/mutants.toml`
- [x] 1.4 Update `openspec/project.md`, `README.md`, `docs/design.md`, `docs/testing.md`
- [x] 1.5 Remove what `longshore_s3` and `longshore_http_client` carried for the cache, with its tests, fuzz parts, documentation and measurements
- [x] 1.6 Add the dated addendum to the specifications kept for history

## 2. Checks and delivery
- [x] 2.1 fmt, clippy in every feature set CI uses, docs, licence headers, packaging check, workspace tests, loom models, a build of every fuzz target, `openspec validate remove-s3-cache --strict`
- [x] 2.2 PR against carverauto/longshore closing #105
- [x] 2.3 Archive this change, in the same PR
