# simulated-disk Specification

## Purpose
A simulated disk in the same seeded simulation as the network: durable and
written state, power loss with torn writes, faults by rate and by placement,
and failed syncs.
## Requirements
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

### Requirement: Power loss
The simulator SHALL offer a power loss that delivers no completion for any
operation in flight, frees every socket and file slot, and leaves each
write not yet synced whole, absent, or cut at a sector boundary, as the
seed decides.

#### Scenario: Torn write
- **WHEN** a write of several sectors is not synced and power is lost
- **THEN** the file holds the old bytes, the new bytes, or new bytes up to a sector boundary followed by old ones

#### Scenario: Overlapping writes
- **WHEN** two unsynced writes overlap and power is lost
- **THEN** the range holds a state that keeping or dropping each write in order could produce

#### Scenario: Operations in flight
- **WHEN** power is lost while a write and a receive are in flight
- **THEN** no completion is delivered for either and their slots are free

#### Scenario: Same seed
- **WHEN** the same run with a power loss is repeated with one seed
- **THEN** the files hold the same bytes both times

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
- **WHEN** a write is cut short by `short_write`
- **THEN** it completes with a count below what was asked, on a sector boundary, and the file holds
  that many of its bytes

#### Scenario: Byte-granular short write
- **WHEN** a buffered write is cut short by `byte_short_write`
- **THEN** it may complete with a count below what was asked ending inside a sector, and the file
  holds that many of its bytes
- **WHEN** a write targets a `direct` handle
- **THEN** intra-sector byte-granular short writes are not injected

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

### Requirement: Failed sync
A sync that fails in the simulator SHALL complete with the I/O error, and
the writes it covered SHALL stay readable and never become durable.

#### Scenario: Retry after a failed sync
- **WHEN** a sync fails, a second sync of the same file succeeds, and power is lost
- **THEN** the writes made before the first sync are absent

#### Scenario: Read after a failed sync
- **WHEN** a sync fails and the file is read
- **THEN** the read returns the written bytes

### Requirement: Placed faults
The simulator SHALL let a test make the file operation with a given number,
counted at submission, fail in a given way, whatever the rates are, and
SHALL count the faults it injected by kind.

#### Scenario: Fault at an operation
- **WHEN** a test places a torn write at the fifth file operation
- **THEN** that operation is torn and no other operation is affected

#### Scenario: Fail after
- **WHEN** a test places "fail after" on a rename
- **THEN** the rename completes with the I/O error and the new name exists

#### Scenario: Write fault on another operation
- **WHEN** a test places a torn write on an operation that is a sync
- **THEN** the sync completes with the I/O error without effect

#### Scenario: Counted
- **WHEN** a run has injected two lost writes
- **THEN** the counter for lost writes reads two

### Requirement: Placed failure of a sync
A fault placed on a sync SHALL fail it as the rate of failed syncs does,
whatever kind the fault is but "fail after": the sync SHALL complete with
the I/O error, and the file's writes it would have covered SHALL stay
readable and never become durable, though a later sync succeeds. "Fail
after" on a sync SHALL make those writes durable and then complete with
the I/O error.

#### Scenario: A placed failure loses the writes it would have covered
- **WHEN** a file is written, a failure is placed on its sync, the file is read, synced again with success, and power is lost
- **THEN** the failed sync completes with the I/O error and is counted, the read returns the written bytes, and the file holds the bytes it held before the write

### Requirement: Misdirected reads
The simulator SHALL let a test place a misdirected read on a file
operation: a read SHALL then complete with success and the bytes of another
sector-aligned range of the same file, the file unchanged; on an operation
that is no read the fault SHALL be a failure. A read that has no other
range of its length in its file SHALL return its own bytes, and SHALL be
neither noted nor counted as misdirected.

#### Scenario: A read placed elsewhere
- **WHEN** a misdirected read is placed on a read of one sector of a file of four
- **THEN** the read completes with its length, and is noted and counted as one misdirected read

#### Scenario: No other place to read from
- **WHEN** a misdirected read is placed on a read of the whole file
- **THEN** the read returns the file's own bytes, and no misdirected read is noted or counted

### Requirement: Misdirections noted by kind
The simulator SHALL note misdirected writes and misdirected reads apart:
for each kind, how many there were, and where in its file each of the last
eight landed or read from and how many bytes; and SHALL count each kind
apart among the faults it injected.

#### Scenario: A write and a read misdirected
- **WHEN** a run misdirects one write by rate and one read by placement
- **THEN** one write and one read are noted, each with a sector-aligned offset other than the one it named and its length, the counters of each kind read one, and no second of either is noted

### Requirement: Power loss keeping any sectors
The simulator SHALL offer a switch, off by default, with which a power loss
keeps any of the sectors of a write no sync covered, each on its own, as a
drive that writes a request's sectors in any order can, rather than a
prefix of them. With the switch off a power loss SHALL keep a prefix, so a
seed SHALL give the same runs as before the switch existed; a write within
one sector SHALL be kept whole or not at all either way.

#### Scenario: Off, a prefix
- **WHEN** a write of four sectors over four synced ones is not synced and power is lost, over many seeds, with the switch off
- **THEN** every file holds a prefix of the new sectors followed by old ones

#### Scenario: On, any sectors
- **WHEN** the same is done with the switch on
- **THEN** some file holds a new sector after an old one, and every sector is old or new

### Requirement: One simulation for files and sockets
Disk faults, network faults and time SHALL come from one seed and one
virtual clock within a simulated machine.

#### Scenario: Replay
- **WHEN** a run with both network and disk faults is repeated with one seed
- **THEN** both runs deliver the same completions in the same order

### Requirement: Files opened for durable writes
The simulated disk SHALL make a completed write to a file opened for durable
writes durable before its completion is delivered, so that it is there and
whole after a power loss with no sync, and SHALL let that write fail as a
sync does at the rate of failed syncs. A write to a file not opened so SHALL
remain losable and tearable by a power loss until it is synced.

The model is stronger than a kernel in two ways, which the documentation
SHALL state: a durable write also makes durable whatever else of the same
file was written and not yet synced, where a kernel syncs the range written;
and a durable write is whole or absent after a power loss, never torn, where
real media can hold part of it.

#### Scenario: Durable without a sync
- **WHEN** records are written to a file opened for durable writes, whose directory entry was synced, and power is lost with no sync, over many seeds
- **THEN** every record is read back whole after the power loss

#### Scenario: The plain file can lose them
- **WHEN** the same records are written to a file not opened so and power is lost with no sync, over many seeds
- **THEN** in some runs records are lost and in some torn at a sector boundary, and the same seed gives the same outcome

#### Scenario: The name is not covered
- **WHEN** a durable write is made to a newly created file whose directory was never synced, and power is lost
- **THEN** the file is not there afterwards

#### Scenario: A failed sync fails the write
- **WHEN** every sync is set to fail and a durable write is made
- **THEN** the write completes with an I/O error, the failure is counted, and its data is absent after a power loss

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

