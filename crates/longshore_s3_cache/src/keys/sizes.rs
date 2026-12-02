// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! How large a key table is, and its share of the backend.

use crate::store::KEY_MOST;
use longshore_common::io::Limits;
use longshore_s3::sigv4::verify::{ACCESS_KEY_MAX, SECRET_MAX};

/// The counts a key table is planned with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeysSizes {
    pub(crate) keys: u32,
    pub(crate) grants: u32,
    pub(crate) id_max: u32,
    pub(crate) secret_max: u32,
    pub(crate) prefix_max: u32,
    pub(crate) file_max: u32,
    pub(crate) reread_ns: u64,
    pub(crate) token_base: u64,
}

impl KeysSizes {
    /// `keys` keys of `grants` grants each at most. Ids and secrets of
    /// SigV4's longest, prefixes as long as the store's keys, a file of
    /// 64 KiB at most, reread every minute, its one token 0.
    #[must_use]
    pub const fn new(keys: u32, grants: u32) -> KeysSizes {
        KeysSizes {
            keys,
            grants,
            id_max: ACCESS_KEY_MAX as u32,
            secret_max: SECRET_MAX as u32,
            prefix_max: KEY_MOST,
            file_max: 64 * 1024,
            reread_ns: 60_000_000_000,
            token_base: 0,
        }
    }

    /// The longest access key id, at most SigV4's 128 bytes.
    #[must_use]
    pub const fn with_id_max(mut self, id_max: u32) -> KeysSizes {
        self.id_max = id_max;
        self
    }

    /// The longest secret, at most 128 bytes.
    #[must_use]
    pub const fn with_secret_max(mut self, secret_max: u32) -> KeysSizes {
        self.secret_max = secret_max;
        self
    }

    /// The longest prefix a grant names, at most 65,535 bytes.
    #[must_use]
    pub const fn with_prefix_max(mut self, prefix_max: u32) -> KeysSizes {
        self.prefix_max = prefix_max;
        self
    }

    /// The longest key file read. A file is read in one read of at most
    /// this many bytes, or of the pool's large buffer if that is shorter,
    /// and one that fills it is refused, since it may have been cut short.
    #[must_use]
    pub const fn with_file_max(mut self, file_max: u32) -> KeysSizes {
        self.file_max = file_max;
        self
    }

    /// How long after one read of the key file the next starts, on the
    /// backend's clock.
    #[must_use]
    pub const fn with_reread_ns(mut self, reread_ns: u64) -> KeysSizes {
        self.reread_ns = reread_ns;
        self
    }

    /// The backend token of the file's read: [`KeysSizes::tokens`] of
    /// them from here, which nothing else on the backend may use.
    #[must_use]
    pub const fn with_token_base(mut self, base: u64) -> KeysSizes {
        self.token_base = base;
        self
    }

    /// The first backend token of the table.
    #[must_use]
    pub const fn token_base(&self) -> u64 {
        self.token_base
    }

    /// How many backend tokens the table uses: one, for the file's read.
    #[must_use]
    pub const fn tokens(&self) -> u64 {
        1
    }
}

/// Why a key table's plan was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeysPlanError {
    /// No key or no grant was asked for.
    Zero,
    /// An id, a secret or a file of no byte, or past its bound.
    Length,
    /// The pool's large buffers or the operations would overflow a `u32`,
    /// or the token does a `u64`.
    Overflow,
}

/// A key table's share of the backend: what [`KeysConfig::plan`] added.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeysConfig {
    pub(crate) sizes: KeysSizes,
    /// The table's large buffer, by its place in the class.
    pub(crate) buf: u32,
    /// Bytes one read of the file asks for.
    pub(crate) read_len: u32,
}

impl KeysConfig {
    /// `limits` with room for a key table of `sizes`: one large buffer the
    /// file is read into, of the file's size if the large buffers had no
    /// size yet, and one operation. Build the backend from the returned
    /// `Limits`, or from `Limits` planned further on top of them, and give
    /// those to [`super::Keys::new`].
    pub fn plan(limits: Limits, sizes: KeysSizes) -> Result<(Limits, KeysConfig), KeysPlanError> {
        if sizes.keys == 0 || sizes.grants == 0 {
            return Err(KeysPlanError::Zero);
        }
        let bounded = |v: u32, most: u32| v > 0 && v <= most;
        let lengths = bounded(sizes.id_max, ACCESS_KEY_MAX as u32)
            && bounded(sizes.secret_max, SECRET_MAX as u32)
            && sizes.prefix_max <= u32::from(u16::MAX)
            && sizes.file_max > 0;
        if !lengths {
            return Err(KeysPlanError::Length);
        }
        let _: u64 = sizes
            .token_base
            .checked_add(sizes.tokens())
            .ok_or(KeysPlanError::Overflow)?;
        let size = match limits.buffer_size() {
            0 => sizes.file_max,
            size => size,
        };
        let more = |n: u32| n.checked_add(1).ok_or(KeysPlanError::Overflow);
        let out = limits
            .with_buffer_size(size)
            .with_buffers(more(limits.buffers())?)
            .with_ops_max(more(limits.ops_max())?);
        let total = out
            .buffers()
            .checked_add(out.small_buffers())
            .and_then(|n| n.checked_add(out.aligned_buffers()))
            .and_then(|n| n.checked_add(out.ring_buffers()));
        if total.is_none() {
            return Err(KeysPlanError::Overflow);
        }
        let config = KeysConfig {
            sizes,
            buf: limits.buffers(),
            read_len: size.min(sizes.file_max),
        };
        Ok((out, config))
    }

    /// The counts the table was planned with.
    #[must_use]
    pub const fn sizes(&self) -> KeysSizes {
        self.sizes
    }

    /// Bytes one read of the key file asks for: a file must be shorter.
    #[must_use]
    pub const fn read_len(&self) -> u32 {
        self.read_len
    }
}
