## 1. Implementation
- [x] 1.1 A start syncs the log's directory after the rename, before the tier is ready
- [x] 1.2 A rewrite syncs the log's directory once the new log is the log
- [x] 1.3 The disk tier's plan holds a file for the directory whenever there is a log
- [x] 1.4 A test: many starts in a row with no planned stop leave no old log behind
- [x] 1.5 The cache's tests, the store's explorations, and the changed lines' mutants pass
- [x] 1.6 `cache_equiv` runs as long as CI runs it with no crash
