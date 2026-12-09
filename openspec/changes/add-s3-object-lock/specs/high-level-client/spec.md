## ADDED Requirements

### Requirement: Object Lock operations through the client
The shareable `Client` SHALL provide async and blocking methods for `get_object_lock_configuration`, `put_object_lock_configuration`, `get_object_retention`, `put_object_retention`, `get_object_legal_hold`, `put_object_legal_hold`, and `erase_version`, using at most one lent `Buffer` (none for `erase_version`) and zero post-build allocations. All Object Lock operations and any `put` carrying Object Lock options SHALL bypass cache shards and go directly to the origin, and key-mutating Object Lock operations (`put` with `ObjectLock`, `put_object_retention`, `put_object_legal_hold`, `erase_version`) SHALL record the key and notify its cache owner (`?x-longshore-notice`) on completion.

#### Scenario: Zero-allocation Object Lock operations via Client
- **WHEN** a caller invokes `get_object_lock_configuration`, `put_object_retention`, and `put_object_legal_hold` on a `Client`
- **THEN** each returns a `Report` and the lent `Buffer` without allocating on the I/O or caller data path

#### Scenario: Object Lock operations bypass cache shards
- **WHEN** a `Client` built with cache shards calls `put` with `ObjectLock`, `put_object_retention`, `put_object_legal_hold`, or `erase_version`
- **THEN** the request is sent directly to the origin rather than a cache shard, and upon completion the key's cache owner is notified via `?x-longshore-notice`
