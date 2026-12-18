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

# Comparison after the move to ultrastate_sweep

`86f7bdd5` and `share-ultrastate-disk` with the explorations on
`ultrastate_sweep` at UltraState's `78050c4`; on 2026-12-18, macOS only.
At the user's decision, the cache's explorations were not compared (the
cache is work in progress; its tests build, also under
`--cfg longshore_explore`, and its ordinary tests pass), and the run of
all 17 deliberate bugs is left to CI. The nine outside the cache had
already run here, and each was found.

## Test names
`cargo test --workspace -- --list` gives the same tests but the 15 of
`longshore_sim`'s `sim_explore`, the old explorer's toy, which went with
it. `ultrastate_sweep` has each but two: `tests/utils/explore_tests.rs`
(covered and merged, shortest list, unsettled, cycle, repeats allowed,
case never reached, replays clean, order budget, kind taken as usual),
`explore_bounds_tests.rs` (depth, states and time bounds),
`explore_audit_tests.rs` (a field left out of the digest, by behaviour
too) and `replay_tests.rs` (an answer out of range). Sampled explorations
and the search on several threads are gone with stateright's checker.

## Results
| | Before | After |
|---|---|---|
| `cargo test --workspace` | all pass | all pass (2,773 passed, 70 ignored) |
| Tests that pin trace hashes | 6 pass | 6 pass, values unchanged |
| Deliberate bugs outside the cache | 9 of 9 found | 9 of 9 found; all 17 in CI |

## Explorations
`scripts/test-explore.sh --part rest`: every exploration covers the same
states. "Generated" is `events + 1` now (the start, then each answer
offered), and agrees everywhere the old walk ran:

| Binary | States | Generated |
|---|---|---|
| `http_explore` | 3,680; 103,217; 623,800 | 15,503; 283,869; 1,478,954 |
| `mailbox_reference` | 331,955 | (checker) |
| `mailbox_explore` | 383,181 | 5,616,706 |
| `file_model` | 54,797; 126,824; 155,827; 294,262; 396,644 | 110,995; 374,315; 431,062; 898,486; 977,865 |
| `tcp_model` | 26,080; 28,709; 36,875; 38,736; 103,874; 154,609 | 50,561; 49,506; 59,391; 77,169; 232,089; 339,387 |
| `store_s3_explore` | 8,728; 19,726; 20,416; 80,469; 232,231 | 14,037; 31,407; 30,455; 121,417; 429,955 |
| `stream_tls_explore` | 3,946; 24,813; 31,841 | 6,594; 45,305; 59,309 (was 6,405; 43,729; 56,029) |

Differences, each by definition:
- The TLS stream ran on stateright's breadth-first search, which expands
  each state once. The walk expands a state again when it reaches it with
  more steps left, so it offers more answers over the same states.
- The deepest list: the old walk counted every visit, merged ones too, and
  one more than the answers; it now reports the answers of the deepest
  state kept (one or two fewer). The stream's and the reference model's
  came from a search on several threads and varied from run to run (91,
  81, 80 and 22); now 90, 80, 76, and a depth of 20 steps.
- `a_list_of_unsynced_writes_too_small_fails_the_exploration` printed the
  101 states it covered before the break it must find; a failed
  exploration prints no count now.

The stream's world now connects in its first step (a build may not ask
the chooser, and the order of the two connections' completions is a
decision), and draws its handshakes from a seeded sequence of its own
(`longshore_tls::seeded::state`), which other worlds built on the thread
in between leave alone.

The merge audit now follows both lists from the start in four runs of 32
quiet points, where the old walk followed one from a copy against its
record. Times were not compared.
