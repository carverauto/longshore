## 1. Implementation
- [ ] 1.1 A start syncs the log's directory after the rename, before the tier is ready
- [ ] 1.2 A rewrite syncs the log's directory once the new log is the log
- [ ] 1.3 The disk tier's plan holds a file for the directory whenever there is a log
- [ ] 1.4 A test: many starts in a row with no planned stop leave no old log behind
- [ ] 1.5 The cache's tests, the store's explorations, and the changed lines' mutants pass
- [ ] 1.6 `cache_equiv` runs as long as CI runs it with no crash
