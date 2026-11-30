## 1. Verify the assumptions
- [x] 1.1 Baseline of the seeded models: `tests/model/baseline.rs` (`file_model`, 40 seeds) and `tests/tcp/model/baseline.rs` (`tcp_model`, 8 seeds), a fingerprint per campaign, the same in debug, release and Linux builds; groups 4 and 5 must keep them
- [x] 1.2 ring 0.17's key agreement cannot be seeded (sealed `SecureRandom`, no key from bytes): TLS explorations are AWS-LC only
- [x] 1.3 Spike: seeded `secure_random`, a seeded X25519 group on `PrivateKey::from_private_key` and a fixed Ed25519 certificate give a TLS 1.3 handshake of 895 bytes, identical for one seed and different for another; unseeded, two ClientHellos differ
- [x] 1.4 Audit of `Files`, `Net`, `S3` and the TLS stream: no real clock, environment, file, hash map or address in the explored code; the diagnostic state of each target and who reads it listed
- [x] 1.5 Results in `design.md` ("Verified behaviour"); the design corrected: seeded setups built per replay, and diagnostics composed out of explored builds (group 2)

## 2. Diagnostics only in real-world builds
- [x] 2.1 `--cfg longshore_explore`: in the `unexpected_cfgs` check-cfg; `scripts/test-explore.sh` builds with it in `target/explore`; clippy runs under it
- [x] 2.2 `longshore_common::Count`: a `u64` normally, zero-sized under the cfg with a getter of 0; the simulator's `disk_counters`, and the HTTP client's and server's counters, use it
- [x] 2.3 Under the cfg the simulator keeps no trace hash and no packet log; the digests name these fields without reading them
- [x] 2.4 The existing explorations (HTTP pool, mailbox) run under the cfg with the same state counts; replay rate measured with and without it and recorded in `design.md` (no measurable change from the cfg alone)
- [x] 2.5 Every crate's tests, without the cfg, unchanged (the seeded tests' trace hashes included)
- [x] 2.6 The costs a profile finds: the pool digested by its nonzero words (`Digester::sparse`) and the server's objects by what they hold; the state counts unchanged

## 3. `Files`
- [x] 3.1 `sim` feature on `longshore_file`; digest of `Files` and its tables (exhaustive destructuring; generations kept, ranks unneeded), of the rig and spy, and of the simulated disk (its own digest, `disk_digest.rs`), with digest tests: same run same digest, one byte of a file changes it, ids do not count
- [x] 3.2 The file model draws from a `Chooser`; the pick of the next operation asks among the operation kinds when scripted and keeps `below(100)` with the weights when seeded; `Fault::PowerLoss` and `Fault::Placed` added; 1.1's baseline kept
- [x] 3.3 The exploration scenario (`tests/model/explore.rs`): the model's run as a `Scenario`, its book in the digest (its statistics and trace compiled out under `longshore_explore`), F1–F10 and "reported once" as invariants, coverage cases
- [x] 3.4 Bounds measured (operations, files, power losses, placed faults; states and time on CI hardware) and recorded in `design.md`; CI bound and `--full` bound chosen
- [x] 3.5 Mutant `file_sync_reports_unsynced`, found (by the durability exploration, F8 at the power loss); and the model's handling of a failed directory sync corrected, which the exploration found
- [x] 3.6 Run in the Linux container (`scripts/test-explore.sh --mutants`): the same states as on macOS, the four file explorations in 3.7 minutes on 4 threads, the mutant found

## 4. `Net` over plain connections
- [x] 4.1 `sim` feature on `longshore_tcp`; `coverage` zero-sized under `longshore_explore` (`Hits`), the model's `Stats` on `Count`; digest of `Net`, its transport and the check world (times and generations kept: leaving them out breaks the merge audit), with a digest test; the receive area's digest by what is out
- [x] 4.2 The TCP model takes each step from a `Chooser` under exploration, after a prelude that asks nothing; `generate` and the fuzzer form unchanged; 1.1's baseline kept and `found/` replay unchanged
- [x] 4.3 The exploration scenario over plain connections: the model's checks and its end (`finish`, pages at rest) as the invariant; delivery in each receive mode and endings under resets; cases a frame received, held, a connection ended
- [x] 4.4 Bounds measured and recorded: calls, a cap on frames sent, one fault, and in pages the card's own course as usual (`Script::usual`, `Kind::Wait`)
- [x] 4.5 Mutant `tcp_frame_tail_dropped`, found by ring delivery
- [x] 4.6 Run in the Linux container: the same states as on macOS, the four in 54 s on 4 threads, the mutant found

## 5. The S3 store
- [x] 5.1 `sim` feature on `longshore_s3`; its four counters on `Count`; digest of `S3`, its slots (a free one by its being free) and credentials (times kept: leaving them out moved nothing), with a digest test
- [x] 5.2 The in-tree server's answer to the next request drawn with each operation (as it should be, slow down, server error, close before response, a fetched body with a bit flipped, every store sending its checksum), at most so many not as they should be
- [x] 5.3 The exploration scenario: store, fetch and erase in flight, retries and backoff, a credential change through the file and the server while operations run; the five properties and coverage cases. Multipart's parts and completion are not explored (5.7)
- [x] 5.4 Bounds measured and recorded: calls, operations, bad answers, one fault, two attempts
- [x] 5.5 Mutant `s3_retry_past_limit`, found by the operations exploration
- [x] 5.6 Run in the Linux container: the same states as on macOS (with the flipped body: operations 73,815, rotation 19,726), the S3 binary's four explorations in 30 s on 4 threads, the mutant found
- [x] 5.7 Multipart's parts and completion explored: begin, two parts at once, complete or abort, the server's answers including a lost response; the server keeping part checksums

## 6. TLS streams
- [x] 6.1 `seeded-tls` feature on `longshore_tls` (AWS-LC only): `seeded_provider()` with `secure_random` and an X25519 group drawing from a seeded sequence per thread (`seed(n)`), and seeded constructors of `ClientSetup` and `ServerSetup`; tests "same seed, same handshake" and "two seeds, two handshakes"; the setups hold no state, so one pair serves every replay and each replay seeds its thread
- [x] 6.2 CI step: `cargo tree -e features` for `longshore` under its default, `sim` and all-features builds shows `longshore_tls` without `seeded-tls`; checked to fail when the feature is forwarded
- [x] 6.3 Fixed Ed25519 certificate for the explorations, compiled in (`seeded::CERT`); `Net` uses the model's own fixed one; session tickets and the session store off
- [x] 6.4 Digest of the TLS state under `sim`: the phase and a running digest of the bytes fed to and taken from rustls during the handshake, the record layer's own state after it, the TLS buffers by their live bytes (measured); a digest test
- [x] 6.5 The exploration of a `Stream` pair under short sends, partial receives, delays, resets and flipped bits: the three properties of "TLS streams explored", and coverage of a flip during and after the handshake
- [x] 6.6 `Net` over TLS-secured connections: group 4's delivery scenario with TLS on, ring and direct, in CI
- [x] 6.7 Bounds measured and recorded
- [x] 6.8 Mutant `tls_flip_delivered`, found by the stream exploration
- [x] 6.9 Run in the Linux container: the same states as on macOS; the stream pair's two in 12 s and `Net` over TLS's two in 100 s on 4 threads; the mutant found

## 7. Wiring and checks
- [x] 7.1 `scripts/test-explore.sh`: the new explorations, their mutants under `--mutants`, the wide runs under `--full`; the `unexpected_cfgs` check-cfg lists the new mutants
- [x] 7.2 The `explore` job stays within its time limit with the new explorations: 14.5 minutes of 30 in the Linux container, measured before the flipped body was drawn; the S3 binary then took 10 s more there, so the limit is kept
- [x] 7.3 `openspec/project.md` testing strategy: the four targets explored, the seeded TLS provider and its CI check
- [x] 7.4 `cargo fmt`; clippy with `--all-features`, `--no-default-features`, each TLS provider alone, and under `--cfg longshore_model`; `scripts/license-headers.py --check`; `scripts/check-package-dev-deps.sh`; `cargo tree` shows no new normal dependency and no `seeded-tls` in the facade
- [x] 7.5 The whole of `scripts/test-explore.sh --mutants` in the Linux container (every exploration passes, the seven mutants found), and the workspace tests (1,182 pass); after the review's changes, the worlds they touched (S3, file, HTTP) and their mutants again in the container, every exploration on macOS with the same states but the two S3 worlds, and the four changed crates' tests (831 pass)
