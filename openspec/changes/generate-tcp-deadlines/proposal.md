# Change: The TCP deadline table, generated from a proved specification

## Why
Longshore is to be specified in TLA+, proved, and as far as possible
generated, beginning with the components that need no model of the
network or the disk (group A). Before every such component follows, one
component goes the whole way: specification, proof, generated core,
comparison with the hand-written code, replacement, test battery and
benchmarks. It answers on one page what every later component would
otherwise answer at its own cost: how a table sized at run time is
generated, how a `u64` time is stored, how a generated step is called
on a hot path, what "functionally equivalent" is shown with, and what
Longshore's tooling and CI need.

The pilot is `longshore_tcp::Deadlines`, the table of one deadline per
connection and listener slot. It is small (85 lines), pure, called on
every pass of `Net`'s loop, and holds one subtle part: a cached earliest
deadline whose freshness `set`, `clear` and `next_due` keep.

## What Changes
- A TLA+ specification of the table, with the cached earliest deadline,
  and its invariants: the cache, when fresh, equals the least deadline;
  `next_due` returns a slot that is due and only such a slot.
- A TLAPS proof that every step keeps the invariants, for any number of
  slots and any time.
- A generated core, `longshore_tcp_deadlines`: `no_std`, no heap, no
  `unsafe`, no dependency, published with Longshore. Its check crate,
  `longshore_tcp_deadlines_check`, is not published.
- A comparison of the generated with the hand-written table: every
  sequence of calls within small bounds, random sequences at production
  sizes, and the existing tests. A difference that makes the generated
  table stricter or safer is documented and accepted; any other stops
  the replacement.
- After the comparison passes: `Deadlines` keeps its API and becomes a
  wrapper around the generated core; the hand-written table goes.
- The full test battery, and benchmarks of both tables before the
  replacement; the generated table must perform alike.
- `rust-version` 1.90.

## Not in this change
- Any other component. Group A follows in its own change, using what
  this one settles.
- Components that submit I/O inline (HTTP pool, TCP connection states,
  S3 slots). Their seam is a question for group A.

## Impact
- New: `verify/tcp_deadlines/` (specification, configurations, proof,
  receipt), `crates/longshore_tcp_deadlines`,
  `crates/longshore_tcp_deadlines_check`, a benchmark `tcp_deadlines`.
- Changed: `crates/longshore_tcp/src/deadline.rs` (the wrapper),
  the workspace's members and `rust-version`, CI.
- Depends on UltraState's change `generate-for-another-repository`.
