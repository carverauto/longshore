// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the cache keeps of what the origin acknowledged: a PUT's body as
//! the new version's block, an upload's parts as its blocks, and the ETag
//! and size of each object a listing names.
//!
//! A body is kept in the chunk it was received into and stored from: the
//! store learns the object's ETag and size, and the chunk becomes block
//! 0 of the new version (`Store::learn`, then `Store::insert`), the store
//! taking a hold of its own. An upload's parts become its blocks in the
//! same way once its completion is acknowledged ([`uploads`]).
//!
//! What describes the new version (its modification time, its
//! encryption, its version id, all the origin says of it) is not all in
//! the write, nor in its answer: the store keeps it not known, and the
//! first read asks the origin about it before it is served from the
//! block kept meanwhile (`fill::confirm`).
//!
//! A listing teaches the store only paths it knows already, or has a free
//! slot for: learning a path with no free slot would make the store give
//! up another, and what it caches of it, for an object nobody has read.
//!
//! Nothing is kept of a key under no mode, of a write that another write
//! of its key was at the origin with, or of a listing that a write was
//! answered during (`consistency`).
//!
//! [`uploads`]: crate::uploads

use crate::cache::Cache;
use crate::request::Kind;
use crate::store::{Path, ETAG_MOST};
use crate::uploads::{self, Up};
use crate::write::KEY_ROOM;
use longshore_common::io::Io;
use longshore_s3::list::{unescape, Listing};
use longshore_s3::multipart::{PartTag, UploadId};
use longshore_s3::report::ETag;

impl Cache {
    /// The PUT of `i` was acknowledged with `etag`: its body becomes
    /// block 0 of the new version, if the store can know it. Whether it
    /// knows the path as the PUT left it.
    pub(crate) fn keep_put<IO: Io>(&mut self, io: &mut IO, i: usize, etag: Option<&ETag>) -> bool {
        let w = self.conns[i].write;
        let (Some(etag), Some(chunk)) = (etag, w.chunk) else {
            return false;
        };
        if !self.keeps(i) {
            return false;
        }
        let now = io.now_ns();
        let from = i * self.cfg.store.sizes.key_max as usize;
        let path = Path::new(w.origin, &self.keys[from..from + w.key_len as usize]);
        let size = u64::from(w.len);
        let Ok(version) = self
            .store
            .learn(&mut self.x, path, (etag.as_bytes(), size), now)
        else {
            return false;
        };
        // An empty object has no block; one the store cannot keep is
        // fetched when it is read.
        if size > 0
            && self
                .store
                .insert(&mut self.x, path, (version, 0), chunk)
                .is_ok()
        {
            self.counts.writes_kept += 1;
        }
        true
    }

    /// The upload `upload` of the key of `i` has begun: keep its parts,
    /// if the table has room.
    pub(crate) fn open_upload<IO: Io>(&mut self, io: &mut IO, i: usize, upload: &UploadId) {
        let w = self.conns[i].write;
        // A key under no mode keeps nothing.
        if !self.keeps(i) {
            return;
        }
        let now = io.now_ns();
        let from = i * self.cfg.store.sizes.key_max as usize;
        let key = &self.keys[from..from + w.key_len as usize];
        if !self.uploads.open((w.origin, key), upload, now) {
            self.counts.uploads_unkept += 1;
        }
    }

    /// The part of `i` was stored with `tag`: keep its chunk under its
    /// upload, if the cache keeps the upload.
    pub(crate) fn keep_part<IO: Io>(&mut self, io: &mut IO, i: usize, tag: &PartTag) {
        let w = self.conns[i].write;
        let (Some(chunk), Kind::UploadPart { part }) = (w.chunk, w.kind) else {
            return;
        };
        let Some(id) = self.upload_id(io, i) else {
            return;
        };
        let now = io.now_ns();
        let from = i * self.cfg.store.sizes.key_max as usize;
        let key = &self.keys[from..from + w.key_len as usize];
        let Some(u) = self.uploads.find(w.origin, key, &id) else {
            return;
        };
        let (store, x) = (&mut self.store, &mut self.x);
        let mut release = |old| {
            let _: bool = store.release(x, old);
        };
        let kept = self
            .uploads
            .keep((u, part), (chunk, w.len, *tag), now, &mut release);
        if kept.is_ok() {
            self.conns[i].write.chunk = None;
            self.counts.parts_kept += 1;
        }
    }

    /// The completion of `i` was acknowledged, the object at `etag`: its
    /// upload's parts become the new version's blocks if the completion
    /// lists exactly them. The upload is let go of either way. Whether
    /// the store knows the path as the completion left it.
    pub(crate) fn complete_upload<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        etag: Option<&ETag>,
    ) -> bool {
        let w = self.conns[i].write;
        let Some(id) = self.upload_id(io, i) else {
            return false;
        };
        let now = io.now_ns();
        let from = i * self.cfg.store.sizes.key_max as usize;
        let key = &self.keys[from..from + w.key_len as usize];
        let Some(u) = self.uploads.find(w.origin, key, &id) else {
            return false;
        };
        let block = self.cfg.store.block();
        let listed = match (w.chunk, self.uploads.table[u].up) {
            (Some(manifest), Up::Open) => {
                let manifest = &io.buf(manifest.buf())[..w.len as usize];
                uploads::listed(manifest, self.uploads.parts_of(u), block)
            }
            (None, _) | (_, Up::Free | Up::Spoiled) => None,
        };
        let mut known = false;
        let listed = listed.filter(|_| self.keeps(i));
        if let (Some((count, size)), Some(etag)) = (listed, etag) {
            let path = Path::new(w.origin, key);
            let learned = self
                .store
                .learn(&mut self.x, path, (etag.as_bytes(), size), now);
            if let Ok(version) = learned {
                known = true;
                let parts = self.uploads.parts_of(u);
                let mut entered = 0;
                for (n, part) in parts[..count].iter().enumerate() {
                    // One the store cannot keep is fetched when it is read.
                    if let Some(chunk) = part.chunk {
                        let at = (version, n as u32);
                        let kept = self.store.insert(&mut self.x, path, at, chunk);
                        entered += u64::from(kept.is_ok());
                    }
                }
                if entered > 0 {
                    self.counts.writes_kept += 1;
                }
            }
        }
        let (store, x) = (&mut self.store, &mut self.x);
        self.uploads.free(u, &mut |chunk| {
            let _: bool = store.release(x, chunk);
        });
        known
    }

    /// Let go of upload `id` of the key of `i`, and of its parts, if the
    /// cache keeps it.
    pub(crate) fn drop_upload(&mut self, i: usize, id: &UploadId) {
        let w = self.conns[i].write;
        let from = i * self.cfg.store.sizes.key_max as usize;
        let key = &self.keys[from..from + w.key_len as usize];
        let Some(u) = self.uploads.find(w.origin, key, id) else {
            return;
        };
        let (store, x) = (&mut self.store, &mut self.x);
        self.uploads.free(u, &mut |chunk| {
            let _: bool = store.release(x, chunk);
        });
    }

    /// Let go of every upload that has gone without a part or its end
    /// for longer than the cache allows at `now_ns`; of all of them if
    /// the cache is stopping.
    pub(crate) fn poll_uploads(&mut self, now_ns: u64) {
        let ns = if self.stopping {
            0
        } else {
            self.cfg.sizes.upload_ns
        };
        while let Some(u) = self.uploads.stale(now_ns, ns) {
            let (store, x) = (&mut self.store, &mut self.x);
            self.uploads.free(u, &mut |chunk| {
                let _: bool = store.release(x, chunk);
            });
            self.counts.uploads_dropped += 1;
        }
    }

    /// The listing of `i` came, `len` bytes in its chunk: learn the ETag
    /// and size of each object it names, of the paths the store knows or
    /// has a free slot for.
    pub(crate) fn learn_listing<IO: Io>(&mut self, io: &mut IO, i: usize, len: u32) {
        let w = self.conns[i].write;
        let Some(chunk) = w.chunk else {
            return;
        };
        // A write answered since the listing was sent may have changed
        // what it names.
        if w.wrote != self.wrote {
            return;
        }
        let now = io.now_ns();
        let doc = io.buf(chunk.buf());
        let doc = &doc[..(len as usize).min(doc.len())];
        // Keys the client asked to have encoded are not the keys: such a
        // listing teaches nothing.
        if doc.windows(14).any(|piece| piece == b"<EncodingType>") {
            return;
        }
        let Ok(listing) = Listing::parse(doc) else {
            return;
        };
        let (key_max, paths) = (self.cfg.store.sizes.key_max, self.cfg.store.sizes.paths);
        for entry in listing.entries() {
            let Ok(entry) = entry else {
                break;
            };
            let (mut key, mut etag) = ([0u8; KEY_ROOM], [0u8; ETAG_MOST]);
            let decoded = unescape(entry.key_raw(), &mut key)
                .zip(entry.etag_raw().and_then(|raw| unescape(raw, &mut etag)));
            let Some((key_len, etag_len)) = decoded.filter(|(k, _)| *k <= key_max as usize) else {
                continue;
            };
            let path = Path::new(w.origin, &key[..key_len]);
            let unkept = self.mode_of(path).is_none();
            if unkept || (self.store.known(path).is_none() && self.store.paths() >= paths as usize)
            {
                continue;
            }
            let fact = (&etag[..etag_len], entry.size());
            if self.store.learn(&mut self.x, path, fact, now).is_ok() {
                self.counts.listed += 1;
            }
        }
    }
}
