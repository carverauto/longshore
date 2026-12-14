## 1. Implementation
- [x] 1.1 Remove the retraction from a start and the retracted record from the log format
- [x] 1.2 Replace the deliberate bug `cache_mark_not_retracted` with `cache_start_dir_not_synced`, found by the explorations of planned stops
- [x] 1.3 Tests that relied on the retraction follow
- [x] 1.4 The cache's tests, its explorations (macOS and Linux), the new bug's exploration, and the changed lines' mutants pass
- [x] 1.5 `cache_equiv` runs as long as CI runs it with no crash
