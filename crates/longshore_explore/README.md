# longshore_explore

The explorer of longshore's explorations: it runs the real code on the
simulator for every list of answers to the simulator's decisions within a
scenario's bounds, merges states by their digests, audits each first merge,
and fails with the shortest list of answers that breaks a property, which
replays as an ordinary test. It also holds the history that the `loom`
model checks are judged by, with stateright's linearizability tester.

Never published: it depends on a fork of stateright, a git dependency.
longshore's crates name it under `[dev-dependencies]` by path; another
repository takes it as a git dependency on this one. A test binary that
explores installs `arena::Arena` as its global allocator:

```rust,ignore
use longshore_explore as explore;

#[cfg(unix)]
#[global_allocator]
static ALLOC: explore::arena::Arena<std::alloc::System> =
    explore::arena::Arena(std::alloc::System);
```

See `scripts/test-explore.sh` and `docs/testing.md`.
