## ADDED Requirements

### Requirement: One disk for several projects
The simulated disk and the chooser SHALL be those of UltraState's crate
`ultrastate_sim`, which UltraGraphDB uses too. Until UltraState has a public
release, the manifest SHALL name the branch `main` of its repository, and
the lock files SHALL hold the commit. Taking a later commit SHALL be a
commit of its own here, with the trace hashes compared. What a test sees
through `SimIo` SHALL be what this specification says.

#### Scenario: A later commit of the disk
- **WHEN** `cargo update -p ultrastate_sim` takes a later commit
- **THEN** the trace hashes are the same, or the commit that takes it says why one differs

#### Scenario: A new commit that nobody took
- **WHEN** UltraState's `main` moves on and the lock file does not change
- **THEN** every build and test here uses the disk it used before

## MODIFIED Requirements

### Requirement: Durable and written state
The simulator SHALL keep, for each file and directory, what is durable
apart from what has been written since, SHALL make writes durable when a
sync of that file or directory completes with success, and SHALL take all
of the disk's memory when the test sets the disk up. It SHALL count, in
every build, the writes and the changes to directories it made durable
because its lists of unsynced ones were full, and an exploration of `Files`
SHALL fail if there are any, since a power loss could not undo them.

#### Scenario: Synced write survives
- **WHEN** a write is synced and power is then lost
- **THEN** a read after the files are opened again returns the write

#### Scenario: Read sees unsynced writes
- **WHEN** a file is written and read back without a sync
- **THEN** the read returns the written bytes

#### Scenario: Rename without a directory sync
- **WHEN** a file is renamed, its directory is not synced, and power is lost
- **THEN** the file is found under its old name or its new one, as the seed decides

#### Scenario: More unsynced writes than the disk was set up for
- **WHEN** a file receives more unsynced writes than the configured number
- **THEN** every write is accepted, the oldest become durable, and the disk counts them

#### Scenario: An exploration whose list is too small
- **WHEN** an exploration of `Files` runs on a disk that remembers fewer unsynced writes than a run makes
- **THEN** the exploration fails and says that writes were made durable for want of room

#### Scenario: No allocation
- **WHEN** file operations and faults run under the allocator that aborts on allocation
- **THEN** the run completes
