## MODIFIED Requirements

### Requirement: Disk faults by rate
The simulator SHALL inject, each at its own seeded rate, short writes (sector-aligned and opt-in
byte-granular, with intra-sector byte cuts disabled on `direct` handles), mid-file short reads,
torn and lost writes both reported and silent, writes to the wrong place, read errors, flipped bits
on read, failed syncs and refused reserves and punches. The byte-granular short-write and mid-file
short-read rates SHALL default to zero so existing seeds draw no extra decisions and keep their
trace hashes.

#### Scenario: Rates at zero
- **WHEN** every disk fault rate is zero
- **THEN** a run's trace hash equals that of the same run before this change

#### Scenario: Short write
- **WHEN** a write is cut short
- **THEN** it completes with a count below what was asked, on a sector boundary, and the file holds
  that many of its bytes

#### Scenario: Short write in a chain
- **WHEN** the write of a write-then-sync chain is cut short
- **THEN** the sync completes as cancelled

#### Scenario: Silent lost write
- **WHEN** a write is lost silently
- **THEN** it completes with its length and a later read returns the bytes that were there before

#### Scenario: Reported torn write
- **WHEN** a write is torn and reported
- **THEN** it completes with the I/O error and the file holds a prefix of it ending on a sector
  boundary

#### Scenario: Read error until rewritten
- **WHEN** a sector has a read error
- **THEN** reads that touch it complete with the I/O error until a write covers the sector, and
  succeed after

#### Scenario: Misdirected write
- **WHEN** a write is misdirected
- **THEN** it completes with its length, its bytes are at another sector-aligned offset of the same
  file, and the range it named is unchanged

#### Scenario: Flipped bit
- **WHEN** a read has a bit flipped
- **THEN** the buffer differs from the file in one bit and a second read without the fault returns
  the file's bytes

#### Scenario: Byte-granular short write and mid-file short read at zero
- **WHEN** the byte-granular short-write and mid-file short-read rates remain at zero
- **THEN** no extra decision is drawn from the chooser and existing trace hashes are unchanged

### Requirement: One disk for several projects
The simulated disk, chooser, plain sockets, and packet link SHALL be those of UltraState's crate
`ultrastate_sim`, which UltraGraphDB uses too. Until UltraState has a public release, the manifest
SHALL name the branch `main` of its repository, and the lock files SHALL hold the commit. Taking a
later commit SHALL be a commit of its own here, with the trace hashes compared. What a test sees
through `SimIo` SHALL be what this specification says.

#### Scenario: A later commit of the disk
- **WHEN** `cargo update -p ultrastate_sim` takes a later commit
- **THEN** the trace hashes are the same, or the commit that takes it says why one differs

#### Scenario: A new commit that nobody took
- **WHEN** UltraState's `main` moves on and the lock file does not change
- **THEN** every build and test here uses the disk it used before

## ADDED Requirements

### Requirement: Direct-transfer alignment and data-only sync
`SimIo` SHALL forward `OpenFlags::direct` alignment validation (returning `-EINVAL` on misaligned
file offset, length, or buffer pointer for `read`/`write`, per-piece length/pointer for
`write_gather`, and offset/length for `punch`) and `Op::FileSync { datasync: true }` (refusing
directory handles with `-EINVAL` and flushing file data and retrieval size on regular files) to
`ultrastate_sim::Disk`.

#### Scenario: Misaligned direct transfer refused
- **WHEN** a file is opened with direct I/O enabled and a `read`/`write` uses a misaligned offset,
  length, or buffer pointer, a `write_gather` includes a misaligned piece, or a `punch` uses a
  misaligned offset or length
- **THEN** the operation completes with `-EINVAL` and leaves the file unchanged

#### Scenario: Data-only sync refuses directory handles
- **WHEN** `Op::FileSync { datasync: true }` runs on an open directory handle
- **THEN** it completes with `-EINVAL`, whereas `Op::FileSync { datasync: false }` succeeds
