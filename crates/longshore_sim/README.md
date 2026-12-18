# longshore_sim

The deterministic simulator of longshore's I/O. `SimIo` implements
`longshore_common::io::Io` with virtual sockets, files, a disk and time,
so that protocol code runs on it unchanged. Every scheduling and fault
decision comes from one seed or a scripted chooser: a run with the same
seed and calls repeats exactly, and its trace hash says so.

- `SimIo`: the engine over the virtual world, with seeded network faults
  (`Faults`), disk faults (`DiskFaults`, `PlacedFault`), power loss and a
  process killed and started again. The disk is UltraState's
  (`ultrastate_sim::Disk`); this crate adapts longshore's file operations,
  buffers and Linux's error numbers to it.
- `choose`: the chooser that answers every random decision, seeded or
  scripted, which the explorer (`longshore_explore`) drives: the one of
  `ultrastate_sim`, with the names of longshore's own faults
  (`LongshoreFaults`).
- `packet`: a link that carries whole packets between two ends with
  seeded loss, duplication, delay and reordering, for a transport with a
  TCP of its own.
- `scenario`: scenarios that run unchanged on any `Io`.

Never published: only tests use it. longshore's crates name it under
`[dev-dependencies]` by path, which `cargo package` leaves out. Another
repository takes it as a git dependency on this one, together with
longshore's other crates from there: Cargo treats `longshore_common` from
crates.io and from git as two crates.

```toml
[dev-dependencies]
longshore_common = { git = "https://github.com/carverauto/longshore" }
longshore_sim = { git = "https://github.com/carverauto/longshore" }
```

It takes the disk and the chooser from UltraState's branch `main`. A program
that uses `ultrastate_sim` as well names the same branch, so that Cargo sees
one crate:

```toml
ultrastate_sim = { git = "https://github.com/ultragraphdb/ultrastate", branch = "main" }
```
