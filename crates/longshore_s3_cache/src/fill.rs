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
//! holds of it. A path known at a version is confirmed the same way,
//! with one HEAD, before a hit its mode does not let serve unasked
//! ([`crate::modes`]). A request waits for such a question while it
//! waits its turn; once it is sent, only if the request's mode takes an
//! answer to a question sent then ([`ANY_SENT`], [`NONE_SENT`]).
//!
//! As many fetches are in flight as the fills are planned for
//! ([`FillSizes`]). One more waits its turn, in the order it came, if
//! there is room to wait, and is refused if there is none. A fetch of a
//! block that has run longer than nine in ten of the cache's latest
//! fetches took is asked of the origin a second time, beside that
//! number: the first of the two to end well is the block, and the other
//! runs to its end with nobody waiting.
//!
//! Every table here is of fixed size, made once: nothing is allocated
//! when a request comes or a fetch ends. The claims do no I/O; the fills
//! do theirs through the origins' stores, and are driven like them:
//!
//! ```text
//! fills.sight(&mut parts, path, tag)            a path not known: ask the origin
//! fills.sight_from(&mut parts, path, tag, from) the same, joining one sent from `from`
//! fills.confirm(&mut parts, path, v, tag)       is the path still at v? ask the origin
//! fills.confirm_from(&mut parts, path, v, tag, from)   joining one sent from `from`
//! fills.want(&mut parts, path, (v, block), tag) a block no tier holds: fetch it
//! while let Some(done) = s3.poll()              each operation that ended:
//!     fills.on_done(&mut parts, done)             false means "not mine"
//! fills.poll(&mut parts)                        start what waited, race what is slow
//! fills.next_answer()                           pull (tag, outcome) until None
//! fills.race_due_ns()                           when to poll again at the latest
//! ```
//!
//! An origin's store is configured with a buffer size of at most the
//! cache's block: it is told no other length of the chunk it receives
//! into ([`FillError::Buffer`]). It takes as many requests at once as
//! the fills may have at it ([`FillSizes::requests`]).

mod answers;
mod books;
mod check;
mod claims;
mod confirm;
mod counts;
#[cfg(feature = "sim")]
mod digest;
mod ended;
mod fills;
pub(crate) mod judge;
mod keys;
mod parts;
mod race;
mod sizes;
mod spoil;
mod start;

pub use claims::{Claim, ClaimError, Claimed, Claims, Failure, Outcome, Waiter};
pub use counts::FillCounts;
pub use fills::{Fills, ANY_SENT, NONE_SENT};
pub use parts::{FillError, Parts};
pub use race::{RACE_FIRST_NS, RACE_SAMPLES};
pub use sizes::FillSizes;
