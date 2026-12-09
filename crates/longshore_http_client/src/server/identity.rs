// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What identifies a stored object and what the server says about it: its
//! version, its encryption and its SHA-256, what a request asks about
//! them, and the response headers that carry them.

use super::*;

/// A SHA-256 checksum header's value: forty-four base64 characters.
pub(super) const SHA256_LEN: usize = 44;
/// A customer key's MD5 in base64: twenty-four characters.
pub(super) const CUSTOMER_MD5_LEN: usize = 24;

/// Maps a body to the value its `x-amz-checksum-sha256` header must have.
pub type Sha256Fn = fn(&[u8]) -> [u8; SHA256_LEN];

/// Which of an object's identifying lines a response carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Lines {
    /// Every one: what a read, a store or a refusal to read a delete
    /// marker carries.
    Full,
    /// Those a 304 carries: no checksum and no range.
    NotModified,
    /// Its version alone, and whether it is a delete marker.
    Version,
}

/// What a request asked about an object's identity.
#[derive(Clone, Copy, Hash)]
pub(super) struct Asked {
    /// The `versionId` the target carried; zero for none.
    pub(super) version: u32,
    /// `x-amz-server-side-encryption: AES256` was sent.
    encrypt: bool,
    /// The `x-amz-checksum-sha256` sent with the request.
    sha256: Option<[u8; SHA256_LEN]>,
    /// A header of a customer's key was sent.
    customer_sent: bool,
    /// The key's MD5, when the algorithm, the key and its MD5 were all
    /// sent, the algorithm `AES256`.
    customer_md5: Option<[u8; CUSTOMER_MD5_LEN]>,
    /// The object whose identity goes on the response, and which lines;
    /// and the range of it the response carries.
    reply: Option<(u32, Lines)>,
    reply_range: Option<(u32, u32)>,
}

impl Asked {
    pub(super) const NOTHING: Asked = Asked {
        version: 0,
        encrypt: false,
        sha256: None,
        customer_sent: false,
        customer_md5: None,
        reply: None,
        reply_range: None,
    };

    /// Read the request's identity headers.
    pub(super) fn read<'a>(header: impl Fn(&str) -> Option<&'a [u8]>) -> Asked {
        let (algorithm, key, md5) = (
            header("x-amz-server-side-encryption-customer-algorithm"),
            header("x-amz-server-side-encryption-customer-key"),
            header("x-amz-server-side-encryption-customer-key-md5"),
        );
        Asked {
            encrypt: header("x-amz-server-side-encryption") == Some(b"AES256"),
            sha256: header("x-amz-checksum-sha256").and_then(|v| v.try_into().ok()),
            customer_sent: algorithm.is_some() || key.is_some() || md5.is_some(),
            customer_md5: md5
                .filter(|_| algorithm == Some(b"AES256") && key.is_some_and(|k| !k.is_empty()))
                .and_then(|v| v.try_into().ok()),
            ..Asked::NOTHING
        }
    }

    /// The request carried a customer's key, but not one that can be used.
    #[inline]
    pub(super) const fn customer_unusable(&self) -> bool {
        self.customer_sent && self.customer_md5.is_none()
    }

    /// Put every identifying line of object `slot` on the response.
    #[inline]
    pub(super) const fn set_reply(&mut self, slot: u32) {
        self.reply = Some((slot, Lines::Full));
    }

    /// Put the `lines` of object `slot` on the response.
    #[inline]
    pub(super) const fn set_reply_lines(&mut self, slot: u32, lines: Lines) {
        self.reply = Some((slot, lines));
    }

    /// The response carries bytes `first..=last` of the object.
    #[inline]
    pub(super) const fn set_reply_range(&mut self, first: u32, last: u32) {
        self.reply_range = Some((first, last));
    }
}

/// What the server keeps about an object's identity.
#[derive(Clone, Copy, Default, Hash)]
pub(super) struct Kept {
    /// Zero when versions are not kept.
    pub version: u32,
    pub encrypted: bool,
    pub sha256: Option<[u8; SHA256_LEN]>,
    /// The MD5 of the customer's key it is stored under, if one.
    pub customer_md5: Option<[u8; CUSTOMER_MD5_LEN]>,
    /// The key's current version is a delete marker, not an object.
    pub marker: bool,
}

impl Server {
    /// Give every stored object a version id, as a bucket with versioning
    /// on does, and serve an object only under the version it has now. A
    /// delete then leaves a delete marker as the key's current version.
    pub fn keep_versions(&mut self) {
        self.versions = Some(0);
    }

    /// Store objects without encrypting them even when asked to, and so
    /// never say they are encrypted: a store that ignores the request.
    pub fn ignore_encryption(&mut self) {
        self.encrypts = false;
    }

    /// Refuse a store whose `x-amz-checksum-sha256` is not what `sum`
    /// gives for its body, with a `BadDigest` error document.
    pub fn check_sha256(&mut self, sum: Sha256Fn) {
        self.sha256 = Some(sum);
    }

    /// Whether a stored body agrees with the SHA-256 claimed for it.
    pub(super) fn sha256_agrees(&self, asked: &Asked, body: &[u8]) -> bool {
        match (self.sha256, asked.sha256) {
            (Some(sum), Some(claimed)) => sum(body) == claimed,
            _ => true,
        }
    }

    /// The next version id, if versions are kept; zero if not.
    pub(super) fn next_version(&mut self) -> u32 {
        if let Some(last) = &mut self.versions {
            *last += 1;
        }
        self.versions.unwrap_or(0)
    }

    /// What to keep about an object stored by a request that asked `asked`.
    pub(super) fn keep(&mut self, asked: &Asked) -> Kept {
        Kept {
            version: self.next_version(),
            encrypted: asked.encrypt && self.encrypts,
            sha256: asked.sha256,
            customer_md5: asked.customer_md5,
            marker: false,
        }
    }

    /// The status that refuses a fetch of object `slot`, if `asked` names
    /// another version of it.
    pub(super) fn refused(&self, asked: &Asked, slot: usize) -> Option<(u16, &'static str)> {
        let o = &self.objects[slot];
        (asked.version != 0 && asked.version != o.kept.version).then_some((404, "Not Found"))
    }

    /// Why a read of object `slot` is refused for the customer key it
    /// carried or did not, if it is.
    pub(super) fn customer_refused(&self, asked: &Asked, slot: usize) -> Option<&'static str> {
        match (self.objects[slot].kept.customer_md5, asked.customer_md5) {
            (Some(kept), Some(sent)) if kept == sent => None,
            (Some(_), _) => Some("The object was stored using a form of Server Side Encryption. The correct parameters must be provided to retrieve the object."),
            (None, _) if asked.customer_sent => {
                Some("The encryption parameters are not applicable to this object.")
            }
            (None, _) => None,
        }
    }

    /// Write the headers that identify the object the response is about.
    pub(super) fn identify(&mut self, w: &mut HeadWriter, i: usize) {
        let asked = &mut self.conns[i].asked;
        let (Some((slot, lines)), range) = (asked.reply.take(), asked.reply_range.take()) else {
            return;
        };
        let c = &self.conns[i];
        let read = matches!(&c.method[..c.method_len], b"GET" | b"HEAD");
        // A read is told the checksum only when it asks, and never of a
        // range; a store is told what it stored.
        let checksums = !read || (c.checksum_mode && range.is_none());
        let o = &self.objects[slot as usize];
        if o.kept.marker && lines != Lines::NotModified {
            let _: &mut HeadWriter<'_> = w.header("x-amz-delete-marker", b"true");
        }
        if o.kept.version != 0 {
            let mut id = *b"sim-v0000000000";
            let n = put_decimal(&mut id[5..], o.kept.version);
            let _: &mut HeadWriter<'_> = w.header("x-amz-version-id", &id[..5 + n]);
        }
        if lines != Lines::Version {
            Self::encryption(w, &o.kept);
        }
        if lines == Lines::Full && checksums {
            if let Some(sum) = o.kept.sha256 {
                let _: &mut HeadWriter<'_> = w.header("x-amz-checksum-sha256", &sum);
            }
        }
        if read && lines == Lines::Full && !o.kept.marker {
            object_lock::write_headers(w, &o.lock);
        }
        if let Some((first, last)) = range.filter(|_| lines == Lines::Full) {
            let mut value = [0u8; 48];
            let mut len = 0;
            for (text, v) in [(&b"bytes "[..], first), (b"-", last), (b"/", o.len)] {
                value[len..len + text.len()].copy_from_slice(text);
                len += text.len();
                len += put_decimal(&mut value[len..], v);
            }
            let _: &mut HeadWriter<'_> = w.header("Content-Range", &value[..len]);
        }
        let mut id = *b"sim-request-0000000000";
        let mut digits = [0u8; 10];
        let n = put_decimal(&mut digits, self.requests as u32);
        id[22 - n..].copy_from_slice(&digits[..n]);
        let _: &mut HeadWriter<'_> = w.header("x-amz-request-id", &id);
    }

    /// The `x-amz-server-side-encryption*` lines of an object kept as `kept`.
    fn encryption(w: &mut HeadWriter, kept: &Kept) {
        if kept.encrypted {
            let _: &mut HeadWriter<'_> = w.header("x-amz-server-side-encryption", b"AES256");
        }
        if let Some(md5) = kept.customer_md5 {
            let _: &mut HeadWriter<'_> =
                w.header("x-amz-server-side-encryption-customer-algorithm", b"AES256");
            let _: &mut HeadWriter<'_> =
                w.header("x-amz-server-side-encryption-customer-key-MD5", &md5);
        }
    }
}

/// Write `v` in decimal at the start of `out`. Returns how many digits.
pub(super) fn put_decimal(out: &mut [u8], v: u32) -> usize {
    let mut digits = [0u8; 10];
    let (mut at, mut v) = (digits.len(), v);
    loop {
        at -= 1;
        digits[at] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    let n = digits.len() - at;
    out[..n].copy_from_slice(&digits[at..]);
    n
}
