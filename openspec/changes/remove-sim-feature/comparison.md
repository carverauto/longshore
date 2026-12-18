# Comparison before and after the first step

`3b20d4c2` (before) and `90a19050` (after), on 2026-12-18. macOS
(Apple silicon, 16 cores) and Linux (the `rust:1-bookworm` container of
`scripts/test-linux.sh`, io_uring).

## Test names
`cargo test -- --list` in the 37 configurations CI builds tests in:
- The 201 tests of `longshore_common/tests/sim` are now those of
  `longshore_sim`, in the same 20 binaries.
- `t1_f19_5_cargo_tree_default_includes_tls_and_plain_sim_excludes_it` is
  now `t1_f19_5_cargo_tree_default_includes_tls` (task 3.2).
- No other test was added or lost. The 133 end-to-end tests that ran only
  with `sim` run without it.

Before the change no CI build was without `sim`: eight crates turned it on
for their own tests.

## Results
| | Before | After |
|---|---|---|
| Workspace (macOS) | 2801 passed, 70 ignored | the same |
| The 15 CI suites (macOS) | all pass | all pass, the same counts |
| Tests that pin trace hashes | 6 pass | 6 pass, values unchanged |
| Linux check programs | 75 ok | 75 ok |
| Linux e2e, fault injection | 334 passed | 334 passed |
| Linux e2e, no TLS | 323 passed | 323 passed |
| Deliberate bugs found | 17 of 17 | 17 of 17 |

On Linux, `client_uring --rotate` failed in about 1 run of 10 at both
commits. The cause lies in that check (`fix/client-uring-flakes`), not in
this change.

## Explorations
`scripts/test-explore.sh --mutants`: every exploration covers the same
states, generates the same and reaches the same depth, except two whose
counts vary from run to run at both commits:
- `sim_explore`'s sampled run and its one-thread time-limit run count what
  they reach in their time.
- `stream_tls_explore`'s `key_update_under_faults_rotates_both_directions_or_fails`
  (stateright's search on 16 threads) reaches depth 91 or 94; its states,
  3,946, and generated, 6,405, are the same.

The explorer's own times, summed per binary:

| Binary | Before | After |
|---|---|---|
| cache_explore | 1,099 s | 1,030 s |
| file_model | 275 s | 266 s |
| tcp_model | 96 s | 77 s |
| http_explore | 69 s | 68 s |
| store_s3_explore | 33 s | 33 s |
| the other five | 19 s | 19 s |
| **Total** | **1,591 s** | **1,492 s** |

The run before shared the machine with heavy builds, and the run after
with a Linux container for its first half; the times show no slowdown.
