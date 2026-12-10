// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! An object slot in the store's table.

use super::consts::{DESCRIBING_MAX, TARGET_MAX};
use super::identity;
use super::multipart::{PARTS_MAX, TAG_LEN};
use super::object_lock::ObjectLockState;

/// An object slot in the store's table, with room for one buffer of data.
pub(super) struct Object {
    pub(super) target: [u8; TARGET_MAX],
    pub(super) target_len: usize,
    pub(super) len: u32,
    pub(super) data: Box<[u8]>,
    pub(super) used: bool,
    pub(super) checksum: Option<[u8; 12]>,
    /// Its `ETag`, worked out once when its bytes are written, not on
    /// every request that names it.
    pub(super) tag: [u8; TAG_LEN],
    /// Content type and metadata headers it was stored with, as raw lines.
    pub(super) describing: [u8; DESCRIBING_MAX],
    pub(super) describing_len: usize,
    /// Its version, encryption and SHA-256.
    pub(super) kept: identity::Kept,
    /// Its Object Lock retention and legal hold state.
    pub(super) lock: ObjectLockState,
    /// Its tags: the `Tagging` document they were put with.
    pub(super) tags: [u8; TAGS_MAX],
    pub(super) tags_len: usize,
    /// How many tags the document holds.
    pub(super) tags_count: u16,
    /// The digest of its bytes, kept until they are written again: every
    /// write of them sets `tag` too, and clears this beside it. Read only
    /// by the digest of a model checker.
    pub(super) data_digest: core::cell::Cell<Option<u128>>,
    /// The multipart upload it was completed from, `0` for none, and its
    /// parts' lengths in order, for a `GetPart` of the completed upload.
    /// No parts with an upload: it was completed from parts not numbered
    /// 1 to n, of which S3 serves none. Every write of the object, a
    /// delete marker put over it among them, clears `upload`.
    pub(super) upload: u32,
    pub(super) part_lens: [u32; PARTS_MAX],
    pub(super) parts: u8,
}

/// The longest `Tagging` document an object keeps.
pub(super) const TAGS_MAX: usize = 1024;

impl Object {
    /// An unused object slot, with room for `buffer_size` bytes of data.
    pub(super) fn empty(buffer_size: u32) -> Object {
        Object {
            target: [0; TARGET_MAX],
            target_len: 0,
            len: 0,
            data: vec![0u8; buffer_size as usize].into_boxed_slice(),
            used: false,
            checksum: None,
            tag: [0; TAG_LEN],
            describing: [0; DESCRIBING_MAX],
            describing_len: 0,
            kept: Default::default(),
            lock: ObjectLockState::default(),
            tags: [0; TAGS_MAX],
            tags_len: 0,
            tags_count: 0,
            data_digest: core::cell::Cell::new(None),
            upload: 0,
            part_lens: [0; PARTS_MAX],
            parts: 0,
        }
    }

    /// Whether the slot holds an object: it is used, and not by a delete
    /// marker.
    #[inline]
    pub(super) const fn live(&self) -> bool {
        self.used && !self.kept.marker
    }

    /// Forget its tags.
    #[inline]
    pub(super) const fn untag(&mut self) {
        (self.tags_len, self.tags_count) = (0, 0);
    }
}
