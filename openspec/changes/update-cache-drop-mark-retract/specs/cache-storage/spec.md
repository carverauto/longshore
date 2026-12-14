## MODIFIED Requirements
### Requirement: A planned stop survives a reboot
The system SHALL end a planned stop by syncing the cache files, the log and the directory each of them lies in, and then appending a mark to the log and syncing it; SHALL take back after a reboot a log that ends in that mark, with nothing behind it; SHALL, at the start that takes a marked log back, write no chunk before its own log is in the marked one's place and the directory that log lies in is synced; and SHALL, at a start that takes no log back, write its name into each cache file and sync it before it writes a chunk.

#### Scenario: A reboot after a planned stop
- **WHEN** a cache is stopped as planned, its machine is rebooted and a cache is built on the same files
- **THEN** the disk tier and the saved memory tier are found as the stop left them

#### Scenario: A crash after the next start
- **WHEN** a cache has started on a marked log and its machine then crashes
- **THEN** the next start finds that start's own log, with no mark, and starts cold, and never serves a chunk written since under the block the marked log named for it

#### Scenario: Power lost during the start that takes a marked log back
- **WHEN** power is lost at any point of the start that takes a marked log back
- **THEN** the start after it finds every block the stop saved, each as itself, or none: the marked log is in place and no chunk was written, or the start's own log is in place for good

#### Scenario: A kill after the next start
- **WHEN** a cache has started on a marked log and its process is then killed, and a cache is built on the same files in the same boot
- **THEN** the log is taken back as that start left it

#### Scenario: Killed before its own log is in place
- **WHEN** a cache starts after a reboot on a marked log and is killed before its own log is in the old one's place, and a cache is built on the same files, in that boot or after another reboot
- **THEN** the marked log is taken back, every block of it: no chunk has been written since the mark while that log is the one in place

#### Scenario: A marked log of files another start has written since
- **WHEN** the start after a planned stop cannot read the log, starts cold and writes chunks, and power is then lost so that the marked log is found again
- **THEN** the log is not taken back: the cold start's name was synced into each cache file before it wrote a chunk, and the log names another

#### Scenario: A start that fails
- **WHEN** an operation of the start after a planned stop fails so that the disk tier is off
- **THEN** no chunk was written, the store comes to rest, and the start after it finds every block the stop saved or starts cold

#### Scenario: A stop that was not planned
- **WHEN** a process is killed, or its machine crashes, without a planned stop
- **THEN** the rule of the log without sync holds: warm within the boot, cold after a reboot
