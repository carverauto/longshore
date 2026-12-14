## ADDED Requirements
### Requirement: The log's directory is synced when a new log takes its place
The system SHALL, when a new log of the disk tier has been renamed over the old one at a start or in a rewrite, open the directory the log lies in, sync it and close it: at a start before the disk tier is ready, and in a rewrite before the next rewrite or a planned stop begins. A step of that which fails SHALL turn the tier off at a start, and SHALL leave the log in use as it is in a rewrite. The disk tier's plan SHALL hold a file for that directory whenever the tier keeps a log.

#### Scenario: Starts in a row with no planned stop
- **WHEN** a cache that keeps a log is killed and started again many times on the same files, with no planned stop between
- **THEN** each start finds room for its new log, its tier is ready, and no log a start replaced is left on the disk

#### Scenario: A rewrite while the cache runs
- **WHEN** the log is rewritten and the new one has taken the old one's place
- **THEN** the directory the log lies in is synced before the next rewrite or a planned stop begins, and the log replaced is gone for good

#### Scenario: The directory cannot be synced after a rewrite
- **WHEN** the directory cannot be opened or synced after a rewrite
- **THEN** the new log stays the log, the tier goes on as before, and the next planned stop syncs the directory again
