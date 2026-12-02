// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! One table of keys and their grants, in arrays made once at its full
//! size: a key's id, its secret, and its grants with their prefixes each
//! lie in a fixed slot.

use super::KeysSizes;

/// What one grant allows: reads and writes under `prefix_len` bytes of
/// its prefix slot, in one origin.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct Grant {
    pub(super) origin: u16,
    pub(super) prefix_len: u16,
    pub(super) read: bool,
    pub(super) write: bool,
}

/// Keys in fixed slots: key `k`'s id at `k * id_max`, its secret at
/// `k * secret_max`, and its grant `g` at `k * grants + g`, whose prefix
/// is at `(k * grants + g) * prefix_max`.
pub(super) struct Table {
    sizes: KeysSizes,
    count: usize,
    ids: Box<[u8]>,
    id_len: Box<[u8]>,
    secrets: Box<[u8]>,
    secret_len: Box<[u8]>,
    grants: Box<[Grant]>,
    grant_count: Box<[u32]>,
    prefixes: Box<[u8]>,
}

/// Why a key or a grant does not fit the table.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Full {
    Keys,
    Grants,
}

impl Table {
    /// An empty table with every slot made.
    pub(super) fn new(sizes: KeysSizes) -> Table {
        let keys = sizes.keys as usize;
        let grants = keys * sizes.grants as usize;
        Table {
            sizes,
            count: 0,
            ids: vec![0; keys * sizes.id_max as usize].into_boxed_slice(),
            id_len: vec![0; keys].into_boxed_slice(),
            secrets: vec![0; keys * sizes.secret_max as usize].into_boxed_slice(),
            secret_len: vec![0; keys].into_boxed_slice(),
            grants: vec![Grant::default(); grants].into_boxed_slice(),
            grant_count: vec![0; keys].into_boxed_slice(),
            prefixes: vec![0; grants * sizes.prefix_max as usize].into_boxed_slice(),
        }
    }

    /// No key.
    pub(super) fn clear(&mut self) {
        self.count = 0;
    }

    /// Keys in the table.
    pub(super) const fn len(&self) -> usize {
        self.count
    }

    /// Key `k`'s id.
    pub(super) fn id(&self, k: usize) -> &[u8] {
        let at = k * self.sizes.id_max as usize;
        &self.ids[at..at + self.id_len[k] as usize]
    }

    /// Key `k`'s secret.
    pub(super) fn secret(&self, k: usize) -> &[u8] {
        let at = k * self.sizes.secret_max as usize;
        &self.secrets[at..at + self.secret_len[k] as usize]
    }

    /// Key `k`'s grants.
    pub(super) fn grants(&self, k: usize) -> &[Grant] {
        let at = k * self.sizes.grants as usize;
        &self.grants[at..at + self.grant_count[k] as usize]
    }

    /// The prefix of key `k`'s grant `g`.
    pub(super) fn prefix(&self, k: usize, g: usize) -> &[u8] {
        let len = self.grants[k * self.sizes.grants as usize + g].prefix_len;
        self.prefix_slot(k, g, len as usize)
    }

    /// The first `len` bytes of the prefix slot of key `k`'s grant `g`.
    pub(super) fn prefix_slot(&self, k: usize, g: usize, len: usize) -> &[u8] {
        let slot = k * self.sizes.grants as usize + g;
        let at = slot * self.sizes.prefix_max as usize;
        &self.prefixes[at..at + len]
    }

    /// The longest id and the longest secret a key may have.
    pub(super) const fn id_secret_max(&self) -> (usize, usize) {
        (self.sizes.id_max as usize, self.sizes.secret_max as usize)
    }

    /// The key whose id is `id`.
    pub(super) fn find(&self, id: &[u8]) -> Option<usize> {
        (0..self.count).find(|k| self.id(*k) == id)
    }

    /// Add a key with no grant; the caller has checked the lengths.
    pub(super) fn push_key(&mut self, id: &[u8], secret: &[u8]) -> Result<usize, Full> {
        let k = self.count;
        if k == self.sizes.keys as usize {
            return Err(Full::Keys);
        }
        let at = k * self.sizes.id_max as usize;
        self.ids[at..at + id.len()].copy_from_slice(id);
        let from = k * self.sizes.secret_max as usize;
        self.secrets[from..from + secret.len()].copy_from_slice(secret);
        (self.id_len[k], self.secret_len[k]) = (id.len() as u8, secret.len() as u8);
        self.grant_count[k] = 0;
        self.count += 1;
        Ok(k)
    }

    /// Room for one more grant of key `k`: its place among the key's
    /// grants, and its prefix slot of `prefix_max` bytes.
    pub(super) fn grant_slot(&mut self, k: usize) -> Result<(usize, &mut [u8]), Full> {
        let g = self.grant_count[k] as usize;
        if g == self.sizes.grants as usize {
            return Err(Full::Grants);
        }
        let slot = k * self.sizes.grants as usize + g;
        let max = self.sizes.prefix_max as usize;
        Ok((g, &mut self.prefixes[slot * max..(slot + 1) * max]))
    }

    /// Keep the grant whose prefix [`Table::grant_slot`] gave room for.
    pub(super) fn push_grant(&mut self, k: usize, grant: Grant) {
        let g = self.grant_count[k] as usize;
        self.grants[k * self.sizes.grants as usize + g] = grant;
        self.grant_count[k] += 1;
    }

    /// Whether key `k` may read, or write, `object_key` in `origin`: as
    /// its grant with the longest prefix of that key in that origin says,
    /// and not at all with none.
    pub(super) fn allows(&self, k: usize, origin: u16, object_key: &[u8], write: bool) -> bool {
        let mut best: Option<Grant> = None;
        for (g, grant) in self.grants(k).iter().enumerate() {
            let longer = best.is_none_or(|b| grant.prefix_len > b.prefix_len);
            if grant.origin == origin && longer && object_key.starts_with(self.prefix(k, g)) {
                best = Some(*grant);
            }
        }
        best.is_some_and(|g| if write { g.write } else { g.read })
    }

    /// Whether two tables hold the same keys with the same grants, in the
    /// same order.
    pub(super) fn same(&self, other: &Table) -> bool {
        self.count == other.count
            && (0..self.count).all(|k| {
                self.id(k) == other.id(k)
                    && self.secret(k) == other.secret(k)
                    && self.grants(k) == other.grants(k)
                    && (0..self.grants(k).len()).all(|g| self.prefix(k, g) == other.prefix(k, g))
            })
    }

    /// What disagrees in the table's books, if anything: a count past its
    /// slots, a length past its bound, a key or a grant twice.
    pub(super) fn broken(&self) -> Option<&'static str> {
        let s = &self.sizes;
        if self.count > s.keys as usize {
            return Some(KEYS_COUNT);
        }
        for k in 0..self.count {
            let lens = self.id_len[k] == 0
                || u32::from(self.id_len[k]) > s.id_max
                || self.secret_len[k] == 0
                || u32::from(self.secret_len[k]) > s.secret_max
                || self.grant_count[k] > s.grants;
            if lens {
                return Some(KEYS_LENGTH);
            }
            if self.find(self.id(k)) != Some(k) {
                return Some(KEYS_TWICE);
            }
            let grants = self.grants(k);
            if grants
                .iter()
                .any(|g| u32::from(g.prefix_len) > s.prefix_max)
            {
                return Some(KEYS_LENGTH);
            }
            for (g, grant) in grants.iter().enumerate() {
                let again = |(h, other): (usize, &Grant)| {
                    other.origin == grant.origin && self.prefix(k, h) == self.prefix(k, g)
                };
                if grants.iter().enumerate().take(g).any(again) {
                    return Some(KEYS_TWICE);
                }
            }
        }
        None
    }
}

pub(super) const KEYS_COUNT: &str = "a key table holds more keys than it has slots";
pub(super) const KEYS_LENGTH: &str = "a key's id, secret, grants or prefix is past its bound";
pub(super) const KEYS_TWICE: &str = "a key table holds a key, or a key's grant, twice";
