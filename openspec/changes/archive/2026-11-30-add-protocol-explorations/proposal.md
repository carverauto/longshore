# Change: Explore the S3 store, TLS streams, `Net` and `Files`

## Why
`add-stateright-checking` explores only the HTTP connection pool and the
mailbox. Most of the protocol code is still checked only by seeded
random runs: the S3 store's retries and credential rotation, TLS
streams, `longshore_tcp`'s `Net` and `longshore_file`'s `Files`. These
are the crates where a bug is most likely. `longshore_tcp`'s seeded model
has already caught two (`tests/tcp/model/found/`). A seeded run tries some
cases; it cannot say that every case within a bound was tried.

## What Changes
- **`Files` explored.** The file model's own random draws (which
  operation, which file, where a fault or power loss falls) go through a
  chooser, so the explorer can try every answer. The existing model of
  what each file must hold, with invariants F1 to F10, becomes the
  explorer's property. Bounds: operations per run, faults and power
  losses per run, files.
- **`Net` explored.** The same for `longshore_tcp`'s model test: the steps
  it generates up front from a seed come from the chooser instead. Its
  checks of what was received become the properties. Plain connections
  first; TLS-secured connections once TLS can be explored. The bounds are
  set per fault campaign.
- **The S3 store explored.** `longshore_s3::S3` against the in-tree HTTP
  server on one simulated `Io`, under the server's scripted answers (slow
  down, server errors, a wrong CRC-64, refusals) and the network faults.
  Covered: retries and their backoff, credential validation and rotation,
  and multipart's parts and completion. Properties:
  - every operation ends exactly once;
  - an object is reported stored only if the server stored it;
  - a wrong checksum is never accepted;
  - retries stay within their limit;
  - an unvalidated credential never signs a caller's request.
- **TLS streams explored.** The simulator gets a deterministic handshake.
  Under a feature of its own, `seeded-tls`, which no facade feature
  forwards, a crypto provider wraps the AWS-LC one and draws its
  randomness and its X25519 keys from a seed. With it, replaying the same answers gives the
  same bytes, which the explorer needs. Then a TLS `Stream` pair is
  explored under short transfers, delays, resets and flipped bits.
  Properties:
  - no corrupt plaintext is ever delivered;
  - a flipped bit ends the stream with an error;
  - close is seen in order on both sides.
- **Digests** for `S3`, `Net`, `Files` and the TLS state, all under `sim`
  (states implement `Digest`; plain values derive `Hash` in every build),
  with incidental state left out:
  - counters read only by getters are left out;
  - times, ids and generations enter as they are, as measured: leaving
    them out moved nothing or broke the merge audit.
  The TLS layer's own state is digested in the same way. rustls's state
  is not hashable, so it is identified by the bytes fed to it so far,
  which with seeded randomness determine it.
- **One deliberate bug per new exploration**, behind
  `--cfg longshore_mutant`, which the exploration must find.
- The new explorations run in `scripts/test-explore.sh` and the
  `explore` CI job, within that job's time limit; their long runs go
  under `--full`.

## Impact
- Affected specs: `model-checking` (requirements added), `tls-providers`
  (the simulator's seeded provider)
- Affected code:
  - `longshore_tls` (seeded provider, under `seeded-tls`);
  - `longshore_stream` (the TLS state's digest);
  - `longshore_tcp`, `longshore_file`, `longshore_s3`: a `sim` feature
    each, digests, mutants;
  - the model tests of `longshore_tcp` and `longshore_file`, which draw
    from a `Chooser`;
  - new exploration tests;
  - `scripts/test-explore.sh`, `ci.yml`.
- Dependencies: none new. `stateright` stays a dev-dependency from the
  fork.
- First principles:
  - **Production builds are unchanged.** Digests and mutants compile only
    under `sim`, tests, or `--cfg longshore_mutant`; the seeded provider
    only under `seeded-tls`.
  - **The seeded provider never reaches a production build.** A
    predictable handshake is a security hole, so `seeded-tls` is turned
    on only by the explorations' own builds (`--features seeded-tls`),
    never by a dev-dependency, and CI checks that no build of the facade
    has it on.
  - **Seeded runs keep their streams.** The models' seeded runs draw
    exactly as before, so every existing seed and saved failure
    (`found/`) replays unchanged.
