# longshore_statechart: dispatch, and the time to compile a declaration

Task 4.2 of `add-statechart`, measured on 2026-12-07 on an Apple M3 Max
(macOS, rustc 1.100.1), one thread.

## Dispatch

`cargo bench -p longshore-bench --bench statechart`: `QHsmTst`, the
machine made to take every topology of a transition, dispatching 4,096
events of its nine signals in an order that is no pattern, written three
ways:

- **declared**: by `statechart!`;
- **by hand**: in the shape the macro expands to, a `match` on the state
  and the signal that falls through to the parent, a transition's exits
  and entries walked along the parents;
- **flat**: one `match` on the leaf and the signal, each transition's
  actions written out. No one would keep that up by hand for a machine
  that changes; it is the floor.

Every action folds its number into a sum, and before anything is
measured the three are run side by side: the same sum, the same variable
and the same leaf after every one of the 4,096 events.

Criterion's median of each of five runs, for 4,096 events:

| Run | declared | by hand | flat |
|---|---|---|---|
| 1 | 30.20 µs | 47.74 µs | 16.86 µs |
| 2 | 30.19 µs | 45.12 µs | 16.59 µs |
| 3 | 29.99 µs | 45.74 µs | 16.63 µs |
| 4 | 30.92 µs | 44.85 µs | 16.66 µs |
| 5 | 30.19 µs | 45.11 µs | 16.56 µs |
| **Median** | **30.19 µs** | **45.12 µs** | **16.63 µs** |
| An event | 7.4 ns | 11.0 ns | 4.1 ns |

The declared machine is not slower than the one written by hand in its
shape: it takes a third less time. Both walk the parents to find a
transition's exits and entries; the declared machine reads each parent
from a table made when the crate is compiled, where the hand-written one
finds it by a `match`. The design held the two to "within each other's
ranges"; they are not, to the declared machine's side. The flattened
`match` is 1.8 times faster than the declared machine, and is reported,
not held to.

## Counting is off

The bench refuses to measure when `longshore_statechart` is built with
its feature `cover` (one build of the bench together with a crate's
tests would turn it on). Built alone, the bench's assembly
(`cargo rustc -p longshore-bench --bench statechart --release -- --emit
asm`) has no reference to the machine's `COVER`: the marks compile to
nothing.

## Compiling a declaration

`bench/spikes/statechart/compile.py <states>` generates a crate with one
machine, three levels of states, each state with an entry action, two
transitions, an internal transition and a choice of two guards and an
`[else]`, and times the crate alone, without the incremental cache: the
median of five builds.

| States | Rows | `cargo check` | `cargo build` | `cargo build --release` |
|---|---|---|---|---|
| 5 (the log's life has 5 states and 14 rows) | 48 | 0.11 s | 0.16 s | 0.22 s |
| 40 (the size the replica is expected to have) | 377 | 0.67 s | 1.37 s | 2.14 s |
| 120 | 1,129 | 3.84 s | 9.23 s | 11.45 s |

The time grows faster than the declaration: three times the rows take
5.4 to 6.7 times as long, since each outcome's row is found by name
in the graph when the crate is compiled. At the replica's size it is a
second or two. The macro's recursion is by the items of one state, not
by the states: these declarations have seven items a state and need no
`recursion_limit`; a state of more than some 120 items does.
