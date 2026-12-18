## Context
`Deadlines` (`crates/longshore_tcp/src/deadline.rs`) holds one deadline
per slot in a boxed slice of `u64`, with `NONE = u64::MAX` for no
deadline. `Net` sizes it at construction to its connections plus its
listeners, sets and clears deadlines as connections change state, asks
`earliest` how long it may sleep, and takes due slots with `next_due`.
A cached earliest deadline saves a scan; `set`, `clear` and `next_due`
mark it stale when they may have changed the minimum. The unit tests in
`tests/tcp/units.rs` and the TCP explorations cover it today.

UltraState generates a core from a TLA+ specification as a pure step,
`step(Node, Event) -> NodeOut`, checks it against tla-rs within the
model's bounds, and proves the specification with TLAPS. Its change
`generate-for-another-repository` adds what this pilot needs: a check
crate for a single machine, generation from a production configuration,
unsigned storage, a step in place and a manifest that stands alone.

## Goals / Non-Goals
Goals:
- One component of Longshore specified, proved, generated, compared,
  and swapped in, with the test battery and benchmarks passing.
- Each question below answered, and the answers written down for group
  A.

Non-goals:
- A generic comparison tool in UltraState. The comparison lives in this
  crate's tests first; group A's change moves it.
- Changing `Deadlines`' behaviour. Where the generated table differs,
  the difference is either stricter and documented, or it stops the
  replacement.

## Decisions

### D1 The specification holds the cache
The node holds the deadlines, the cached earliest deadline and whether
it is fresh, as the hand-written table does. The cache is the subtle
part, so it is what the proof is for: `Fresh => Earliest = Min(At)`.
Events are `Set(slot, at)`, `Clear(slot)`, `Earliest` and
`NextDue(now)`; the last two have outputs. `get` reads the node and is
not an event.

### D2 The size at run time, the limit at generation
`Net` chooses the number of slots at run time; generated types are
sized at generation. The node holds a fixed array of `MaxSlots`
deadlines and a field `size`, set once by an event `Open(n)` that the
wrapper sends at construction; the invariant says no slot at or past
`size` holds a deadline, and the scans stop at `size`. `MaxSlots` is the
production configuration's constant: the largest `connections +
listeners` the TCP configuration accepts, at most the generator's limit
of 65,536. The wrapper boxes the node once, at construction.

Question to settle in task 1: the limit the TCP configuration accepts
today. If it exceeds 65,536, the configuration gains that limit.

### D3 Times as `u64`
Deadlines range over `0..2^63-1` in the production configuration,
stored as `u64` with UltraState's `--unsigned`. The hand-written table
clamps a deadline to `u64::MAX - 1`; the wrapper clamps to `2^63 - 1`,
which no caller reaches (`Net` adds a timeout to a monotonic clock in
nanoseconds). The comparison treats the two clamps as one documented
difference.

### D4 The step in place
The node of 65,536 slots is 512 KiB; copying it on each call would cost
more than the table's work. The wrapper calls `step_in_place`
(`--in_place`); the check crate compares it with `step`.

### D5 Functional equivalence, three ways
Before the replacement, both tables run side by side behind one test
harness that calls both and compares every return value and, after
every call, `get` of every slot:
1. Exhaustive: `ultrastate_sweep` explores every sequence of calls on
   three slots with times 0..3 up to a stated depth.
2. Production sizes: random sequences on up to 4,096 slots with full
   `u64` times, from the property tests Longshore already uses.
3. The existing unit tests and TCP explorations, run against the
   generated table.
Each difference is written into `comparison.md` with its class: the
generated table is stricter or safer (for example, a slot out of range
refused instead of a panic on the index) and accepted; or anything
else, which stops the replacement until the specification or the
hand-written code is corrected and the user decides.

### D6 Performance alike
A benchmark `tcp_deadlines` in `longshore-bench` measures both tables
before the replacement, at 64, 1,024 and 16,384 slots: churn of `set`
and `clear`, `earliest` after churn, and a sweep of `next_due`. The
generated table passes when no case is more than 10 % slower than the
hand-written one. A slower case is investigated and reported, not
accepted silently.

### D7 Files and tooling
`verify/tcp_deadlines/` holds `config.path`, `crate.toml`, `spec/`,
`Model.cfg`, `Production.cfg`, `proof/` and the receipt.
`conformance/receipts.tsv` lists the receipt. The generated core is a
workspace member and published; its check crate is a member with
`publish = false`, and the package check refuses it in a published
manifest. CI runs, for this component: regeneration from both
configurations, `same-but-constants`, the receipt check and the proof
gate, all through UltraState's scripts with `--root`.

## Risks / Trade-offs
- [The generated table is slower] → D6 measures before the replacement;
  the in-place step (D4) removes the largest cost known in advance.
- [The specification describes what the code should do, not what it
  does] → D5 compares with the hand-written code, not with the
  specification alone.
- [Longshore's CI grows] → the proof gate and receipt check run only
  when `verify/` or the generated crates change.
- [UltraState's tooling changes under the pilot] → Longshore names
  UltraState by the branch `main`, and the lock file holds the commit.

## Migration Plan
1. UltraState's tooling, then this specification and proof.
2. Generate, compare, benchmark: the hand-written table stays in use.
3. Replace, run the battery, archive with the answers for group A.
Undo: restore `deadline.rs` from the commit before the replacement.

## Open Questions
- D2's limit, settled in task 1.
- Whether the comparison harness's interface fits components with
  inline I/O. Group A answers it.
