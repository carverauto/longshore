// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The in-tree server answers as Amazon S3 does: object queries and their
//! `response-*` overrides and `partNumber`, the preconditions of reads and
//! deletes, missing keys, delete markers, customer keys, tags, requester
//! pays and the expected bucket owner. Each request is written by hand and
//! each answer is checked line by line. A cache in front of this server
//! is tested by comparing its answers with these.

#[cfg(test)]
mod common;
#[cfg(test)]
#[path = "s3_semantics/conditions.rs"]
mod conditions;
#[cfg(test)]
#[path = "s3_semantics/get_part.rs"]
mod get_part;
#[cfg(test)]
#[path = "s3_semantics/keys.rs"]
mod keys;
#[cfg(test)]
#[path = "s3_semantics/object_lock.rs"]
mod object_lock;
#[cfg(test)]
#[path = "s3_semantics/object_lock_batch.rs"]
mod object_lock_batch;
#[cfg(test)]
#[path = "s3_semantics/object_lock_enforcement.rs"]
mod object_lock_enforcement;
#[cfg(test)]
#[path = "s3_semantics/object_lock_listing.rs"]
mod object_lock_listing;
#[cfg(test)]
#[path = "s3_semantics/origin.rs"]
mod origin;
#[cfg(test)]
#[path = "s3_semantics/queries.rs"]
mod queries;
#[cfg(test)]
#[path = "s3_semantics/tagging.rs"]
mod tagging;
#[cfg(test)]
#[path = "s3_semantics/versions.rs"]
mod versions;
