## 1. Verify the assumptions
- [ ] 1.1 Record each file-model seed's statistics and trace hash (every campaign, release seeds) and each TCP-model seed's statistics; kept as the baseline that groups 2 and 3 must reproduce
- [ ] 1.2 Confirm that ring 0.17's key agreement cannot take given private-key bytes (so TLS explorations are AWS-LC only)
- [ ] 1.3 Spike: a client and server handshake on the simulator with seeded `secure_random`, a seeded X25519 group built on `PrivateKey::from_private_key`, and a fixed Ed25519 certificate, run twice with one seed, give the same bytes; with two seeds, different bytes
- [ ] 1.4 Audit `Files`, `Net`, `S3` and the TLS stream for state that depends on an address, a real clock, a hash map's order or a global; list each and decide how its digest leaves it out
- [ ] 1.5 Record the results in `design.md` ("Verified behaviour") and correct the design where an assumption fails

## 2. `Files`
- [ ] 2.1 `sim` feature on `longshore_file`; digest of `Files` and its tables (exhaustive destructuring, ids as ranks, statistics left out), with digest tests: same run same digest, one byte of a file changes it, ids do not count
- [ ] 2.2 The file model draws from a `Chooser`; the pick of the next operation asks among the operation kinds when scripted and keeps `below(100)` with the weights when seeded; `Fault::PowerLoss` and `Fault::Placed` added; 1.1's baseline reproduced
- [ ] 2.3 The exploration scenario (`tests/model/explore.rs`): the model's run as a `Scenario`, its book in the digest without statistics or trace, F1–F10 and "reported once" as invariants, coverage cases
- [ ] 2.4 Bounds measured (operations, files, power losses, placed faults; states and time on CI hardware) and recorded in `design.md`; CI bound and `--full` bound chosen
- [ ] 2.5 Mutant `file_sync_reports_unsynced`, found
- [ ] 2.6 Run in the Linux container (`scripts/test-explore.sh --mutants`)

## 3. `Net` over plain connections
- [ ] 3.1 `sim` feature on `longshore_tcp`; digest of `Net` and its transport (coverage and hit counters left out, deadlines as time remaining, generations as ranks), with digest tests
- [ ] 3.2 The TCP model takes each step from a `Chooser` under exploration; `generate` and the fuzzer form unchanged; 1.1's baseline and `found/` replay unchanged
- [ ] 3.3 The exploration scenario over plain connections: the model's checks as invariants, lent buffers returned at the end, coverage cases per fault kind
- [ ] 3.4 Bounds measured and recorded; CI and `--full` bounds chosen
- [ ] 3.5 Mutant `tcp_frame_tail_dropped`, found
- [ ] 3.6 Run in the Linux container

## 4. The S3 store
- [ ] 4.1 `sim` feature on `longshore_s3`; digest of `S3`, its slots and credentials (counters left out, `Waiting { until }` as time remaining, `resolver_cycles` as acted-on or not), with digest tests
- [ ] 4.2 The in-tree server's behaviour per request answered by the chooser (`Normal`, slow down, server error, wrong checksum, refusal, close before response)
- [ ] 4.3 The exploration scenario: store, fetch and erase in flight, retries and backoff, a credential change through the provider while operations run, multipart's parts and completion; the five properties of "S3 store explored" and coverage cases
- [ ] 4.4 Bounds measured and recorded; CI and `--full` bounds chosen
- [ ] 4.5 Mutant `s3_retry_past_limit`, found
- [ ] 4.6 Run in the Linux container

## 5. TLS streams
- [ ] 5.1 `seeded-tls` feature on `longshore_tls` (AWS-LC only): `seeded_provider(seed)` with seeded `secure_random` and a seeded X25519 group; tests "same seed, same handshake" and "two seeds, two handshakes"
- [ ] 5.2 CI step: `cargo tree -e features` for `longshore` under its default, `sim` and all-features builds shows `longshore_tls` without `seeded-tls`; checked to fail when the feature is forwarded
- [ ] 5.3 Fixed Ed25519 certificate for the explorations, built once per process; session tickets off
- [ ] 5.4 Digest of the TLS state under `sim`: the phase and a running digest of the bytes fed to and taken from rustls during the handshake, the record layer's own state after it; digest tests
- [ ] 5.5 The exploration of a `Stream` pair under short sends, partial receives, delays, resets and flipped bits: the three properties of "TLS streams explored", and coverage of a flip during and after the handshake
- [ ] 5.6 `Net` over TLS-secured connections: group 3's scenario with TLS on; in CI or under `--full`, by what the measurement shows
- [ ] 5.7 Bounds measured and recorded
- [ ] 5.8 Mutant `tls_flip_delivered`, found
- [ ] 5.9 Run in the Linux container

## 6. Wiring and checks
- [ ] 6.1 `scripts/test-explore.sh`: the new explorations, their mutants under `--mutants`, the wide runs under `--full`; the `unexpected_cfgs` check-cfg lists the new mutants
- [ ] 6.2 The `explore` job stays within its time limit with the new explorations; the limit raised only if the measurements require it
- [ ] 6.3 `openspec/project.md` testing strategy: the four targets explored, the seeded TLS provider and its CI check
- [ ] 6.4 `cargo fmt`; clippy with `--all-features`, `--no-default-features`, each TLS provider alone, and under `--cfg longshore_model`; `scripts/license-headers.py --check`; `scripts/check-package-dev-deps.sh`; `cargo tree` shows no new normal dependency and no `seeded-tls` in the facade
- [ ] 6.5 The whole of `scripts/test-explore.sh --mutants` in the Linux container, and the workspace tests
