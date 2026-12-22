## ADDED Requirements

### Requirement: Object Lock operations through the client
The shareable `Client` SHALL provide async and blocking methods for `get_object_lock_configuration`, `put_object_lock_configuration`, `get_object_retention`, `put_object_retention`, `get_object_legal_hold`, `put_object_legal_hold`, and `erase_version`, using at most one lent `Buffer` (none for `erase_version`) and zero post-build allocations.

#### Scenario: Zero-allocation Object Lock operations via Client
- **WHEN** a caller invokes `get_object_lock_configuration`, `put_object_retention`, and `put_object_legal_hold` on a `Client`
- **THEN** each returns a `Report` and the lent `Buffer` without allocating on the I/O or caller data path
