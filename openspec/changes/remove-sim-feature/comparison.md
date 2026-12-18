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

# Comparison after the second step

`38ea7ff9` (the first step) and `share-ultrastate-disk`, whose
`longshore_sim` takes the disk and the chooser from `ultrastate_sim` at
UltraState's `1f84eea6`; on 2026-12-18, macOS only.

## Test names
The 37 configurations list the same tests as after the first step, except:
- The chooser's own tests left `sim_choose` (14 of its 20), and
  `sim_disk` lost `invalid_sector_size_panics_at_setup`. `ultrastate_sim`
  has each: `tests/types/script`, `tests/types/chooser`, `tests/types/prng`
  and `tests/types/disk`. `an_answer_out_of_range_is_refused` became the
  explorer's: a run that departs from its list aborts
  (`sim_explore::a_list_that_departs_from_its_run_aborts`).
- `file_model::explored::tests::a_list_of_unsynced_writes_too_small_fails_the_exploration`
  is new (task 6.4).

## Results
| | First step | Second step |
|---|---|---|
| The 15 CI suites (macOS) | all pass | all pass, the same counts but for the tests above |
| Tests that pin trace hashes | 6 pass | 6 pass, values unchanged |
| Deliberate bugs found | 17 of 17 | 17 of 17 |

## Explorations
`scripts/test-explore.sh --mutants`: every exploration covers and generates
the same states as at the baseline. The deepest answer differs where a
search runs on several threads beside others, and varies between runs of
one build: `stream_tls_explore` 84 or 81 and 94 or 91, and
`mailbox_reference`, a stateright model that does not use the simulator,
23 or 22. `sim_explore`'s sampled and time-limited runs count what they
reach in their time. The explorer's times sum to 1,547 s (1,492 s after the
first step, 1,591 s before it), on a machine shared with another session's
builds.
