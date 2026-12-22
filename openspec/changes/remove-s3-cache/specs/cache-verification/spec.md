## REMOVED Requirements
### Requirement: Four checks from the first commit
**Reason**: The experimental S3 cache is removed: it was found buggy, never published and never used (carverauto/longshore#105).
**Migration**: None; nothing used it. Its code and specification stay in git history.

### Requirement: Simulation with faults
**Reason**: The experimental S3 cache is removed: it was found buggy, never published and never used (carverauto/longshore#105).
**Migration**: None; nothing used it. Its code and specification stay in git history.

### Requirement: Concurrency model checked with loom
**Reason**: The experimental S3 cache is removed: it was found buggy, never published and never used (carverauto/longshore#105).
**Migration**: None; nothing used it. Its code and specification stay in git history.

### Requirement: Mutation tested with cargo-mutants
**Reason**: Its capability goes with the S3 cache (carverauto/longshore#105), but the mutation testing of the other crates stays.
**Migration**: `model-checking` takes it over as *Readers of outside bytes mutation tested*.
