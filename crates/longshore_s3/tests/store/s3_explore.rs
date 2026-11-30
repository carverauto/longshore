// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The S3 store explored: every decision of a short run answered in every
//! way the bounds allow, against the in-tree server on one simulated `Io`.

#[cfg(test)]
#[path = "creds_world.rs"]
#[expect(
    dead_code,
    reason = "the credential world is shared with the credential tests; this binary uses part of it"
)]
mod creds_world;
#[cfg(test)]
#[path = "../../../longshore_common/tests/explore/mod.rs"]
#[expect(
    dead_code,
    unused_imports,
    reason = "the explorer is shared by every exploration; this one uses part of it"
)]
mod explore;
#[cfg(test)]
#[path = "s3_explore/multipart.rs"]
mod multipart;
#[cfg(test)]
#[path = "s3_explore/scenario.rs"]
mod scenario;
#[cfg(test)]
#[path = "s3_explore/setup.rs"]
mod setup;
