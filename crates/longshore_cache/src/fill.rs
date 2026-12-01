// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The filling half of a cache: what fetches the blocks no tier holds.
//!
//! A block is fetched once, however many requests need it at that
//! moment: the first claims it and fetches, the others wait for that
//! fetch, and every one of them is answered when it ends, with the block
//! or with the origin's failure ([`Claims`]).
//!
//! [`Fills`] are the fetches in flight. A block is fetched through the
//! origin's store on the same backend ([`longshore_s3::s3::S3`]), with
//! one GET of exactly the block's bytes that names the object's version
//! by its ETag, into a memory chunk taken from the cache's
//! [`Store`](crate::store::Store): the chunk the block is served from.
//! It is entered there only when the origin's answer is a success for
//! exactly the bytes asked, of the block's length, about the version
//! named, and when the origin's checksum, where one came that covers the
//! bytes, matches them. A path the cache does not know is asked about
//! first, with one HEAD: no block of it is fetched before the origin
//! has said which object is there. An origin that says the object is
//! another version, or gone, makes the cache forget the path and all it
//! holds of it.
//!
//! Every table here is of fixed size, made once: nothing is allocated
//! when a request comes or a fetch ends. The claims do no I/O; the fills
//! do theirs through the origin's store, and are driven like it:
//!
//! ```text
//! fills.sight(&mut parts, path, tag)            a path not known: ask the origin
//! fills.want(&mut parts, path, (v, block), tag) a block no tier holds: fetch it
//! while let Some(done) = s3.poll()              each operation that ended:
//!     fills.on_done(&mut parts, done)             false means "not mine"
//! fills.next_answer()                           pull (tag, outcome) until None
//! ```
//!
//! The origin's store is configured with a buffer size of at most the
//! cache's block: it is told no other length of the chunk it receives
//! into ([`FillError::Buffer`]).

mod answers;
mod books;
mod check;
mod claims;
mod counts;
mod ended;
mod fills;
mod judge;
mod keys;
mod sizes;

pub use claims::{Claim, ClaimError, Claimed, Claims, Failure, Outcome, Waiter};
pub use counts::FillCounts;
pub use fills::{FillError, Fills, Parts};
pub use sizes::FillSizes;
