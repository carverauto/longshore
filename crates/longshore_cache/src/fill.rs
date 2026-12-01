// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The filling half of a cache: what fetches the blocks no tier holds.
//!
//! A block is fetched once, however many requests need it at that
//! moment: the first claims it and fetches, the others wait for that
//! fetch, and every one of them is answered when it ends, with the block
//! or with the origin's failure ([`Claims`]). Claims are a table of fixed
//! size, made once: nothing is allocated when a request comes or a fetch
//! ends, and nothing here does I/O.

mod check;
mod claims;
mod keys;

pub use claims::{Claim, ClaimError, Claimed, Claims, Failure, Outcome, Waiter};
