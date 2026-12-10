// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Optional headers for a store: content type, user metadata, storage class
//! and anything else the store understands, such as server-side encryption.
//!
//! An [`Options`] value has a fixed capacity and is `Copy`. It is built
//! before the request and each method fails if the addition does not fit or
//! is not allowed, so nothing is found out halfway through a request. The
//! operation keeps a copy, and every attempt sends and signs the same headers.
//!
//! It holds what a client may send with a write: [`OPTIONS_MAX`] headers in
//! [`OPTIONS_BYTES`] of names and values, more than a store accepts in a
//! request head. A header the store would set itself for the same request,
//! such as a checksum or `If-None-Match`, is replaced by the one given here:
//! see the methods that take options.

use crate::object_lock::{LegalHold, ObjectLockMode};
use crate::time::iso8601_utc;

/// Entries one value holds.
pub const OPTIONS_MAX: usize = 64;
/// Bytes of names and values one value holds in total.
pub const OPTIONS_BYTES: usize = 8192;
/// The longest name, so that a prefixed name always fits where it is built.
pub(crate) const NAME_MAX: usize = 96;
/// The longest vendor prefix a name may be given: `x-goog-`.
pub(crate) const PREFIX_MAX: usize = 7;

/// Headers an option may not carry: the ones the client sets itself on
/// every request from its own state (the signature, the date, the payload
/// hash, the session token, the framing), the ones that name what the
/// operation is about (a range, a copy's source), and the hop-by-hop
/// headers that belong to one connection, not to the object.
const RESERVED: [&str; 21] = [
    "authorization",
    "connection",
    "content-length",
    "expect",
    "host",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "range",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "x-amz-content-sha256",
    "x-amz-copy-source",
    "x-amz-date",
    "x-amz-security-token",
    "x-goog-copy-source",
    "x-goog-hash",
    "x-goog-if-generation-match",
];

/// Whether [`Options::header`] refuses `name`, in any case: a header the
/// client sets itself on every request, one that names what the operation
/// is about, or a hop-by-hop header. A relay leaves these out; every other
/// header a client sends can be carried.
pub fn is_reserved(name: &str) -> bool {
    RESERVED.iter().any(|r| r.eq_ignore_ascii_case(name))
}

/// The reserved names a request sent on whole with
/// [`S3::forward`](crate::s3::S3::forward) carries as its client gave
/// them ([`Options::forwarded`]).
pub const FORWARDED: [&str; 2] = ["range", "x-amz-copy-source"];

/// Whether `name` is one a request sent on whole carries, though
/// [`is_reserved`].
#[must_use]
pub fn is_forwarded(name: &str) -> bool {
    FORWARDED.iter().any(|r| r.eq_ignore_ascii_case(name))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
enum Naming {
    /// The name is sent as stored.
    Plain,
    /// The stored name follows the vendor's prefix: `x-amz-` or `x-goog-`.
    Vendor,
}

/// What follows the vendor's prefix in a header's name, if it has one: the
/// part a name given in full shares with the same header given by a method.
fn vendor_part(naming: Naming, name: &[u8]) -> Option<&[u8]> {
    match naming {
        Naming::Vendor => Some(name),
        Naming::Plain => name
            .strip_prefix(b"x-amz-")
            .or_else(|| name.strip_prefix(b"x-goog-")),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
struct Entry {
    naming: Naming,
    name: (u16, u16),
    value: (u16, u16),
}

/// Optional request headers, held without allocation.
#[derive(Clone, Copy)]
pub struct Options {
    bytes: [u8; OPTIONS_BYTES],
    used: u16,
    entries: [Entry; OPTIONS_MAX],
    count: u8,
    once: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options::new()
    }
}

/// Two values are equal when they hold the same headers in the same order.
impl PartialEq for Options {
    fn eq(&self, other: &Options) -> bool {
        self.held() == other.held() && self.once == other.once
    }
}

impl Eq for Options {}

/// Only what is held: the bytes past it are left over from before.
impl core::hash::Hash for Options {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        (self.held(), self.once).hash(state);
    }
}

impl core::fmt::Debug for Options {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut list = f.debug_list();
        for (prefix, name, value) in self.headers("x-amz-") {
            let _: &mut core::fmt::DebugList<'_, '_> = list.entry(&(prefix, name, value));
        }
        list.finish()
    }
}

impl Options {
    /// No options.
    pub const fn new() -> Options {
        let none = Entry {
            naming: Naming::Plain,
            name: (0, 0),
            value: (0, 0),
        };
        Options {
            bytes: [0; OPTIONS_BYTES],
            used: 0,
            entries: [none; OPTIONS_MAX],
            count: 0,
            once: false,
        }
    }

    /// The operation these go with is sent once, never again: for a
    /// relay, whose client decides itself whether to try again, and must
    /// be told what the store answered the first time.
    #[must_use]
    pub const fn once(mut self) -> Options {
        self.once = true;
        self
    }

    /// Whether the operation is sent once ([`Options::once`]).
    #[must_use]
    pub const fn is_once(&self) -> bool {
        self.once
    }

    /// Whether there are no options.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// How many headers there are.
    pub fn len(&self) -> usize {
        usize::from(self.count)
    }

    /// The bytes and entries in use.
    fn held(&self) -> (&[u8], &[Entry]) {
        (
            &self.bytes[..usize::from(self.used)],
            &self.entries[..usize::from(self.count)],
        )
    }

    /// Hold nothing again, without clearing the bytes.
    pub(crate) fn clear(&mut self) {
        (self.used, self.count) = (0, 0);
    }

    /// Hold what `from` holds, copying only what is in use.
    pub(crate) fn assign(&mut self, from: &Options) {
        let (bytes, entries) = from.held();
        self.bytes[..bytes.len()].copy_from_slice(bytes);
        self.entries[..entries.len()].copy_from_slice(entries);
        (self.used, self.count, self.once) = (from.used, from.count, from.once);
    }

    fn push(self, naming: Naming, parts: &[&str], value: &str) -> Option<Options> {
        self.push_allowing(naming, parts, value, &[])
    }

    /// As `push`, a reserved name in `allowed` taken as any other.
    fn push_allowing(
        mut self,
        naming: Naming,
        parts: &[&str],
        value: &str,
        allowed: &[&str],
    ) -> Option<Options> {
        let name_len: usize = parts.iter().map(|p| p.len()).sum();
        let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
        let name_ok = name_len > 0
            && name_len <= NAME_MAX - PREFIX_MAX
            && parts.iter().all(|p| p.bytes().all(token));
        // A value is text without control characters: no line breaks. A
        // tab is allowed, and so is text past ASCII, which a store keeps.
        let value_ok = value
            .bytes()
            .all(|b| b == b'\t' || (b >= b' ' && b != 0x7f));
        let start = usize::from(self.used);
        let end = start + name_len + value.len();
        if !name_ok || !value_ok || self.len() == OPTIONS_MAX || end > OPTIONS_BYTES {
            return None;
        }
        let mut at = start;
        for part in parts {
            self.bytes[at..at + part.len()].copy_from_slice(part.as_bytes());
            at += part.len();
        }
        self.bytes[start..at].make_ascii_lowercase();
        self.bytes[at..end].copy_from_slice(value.as_bytes());
        let name = &self.bytes[start..at];
        // The same header may be named in full or through the method for
        // it, which leaves the vendor's prefix off. Neither form may repeat
        // the other.
        let taken = |this: &Options| {
            this.entries[..this.len()].iter().any(|e| {
                let other = this.slice(e.name);
                if e.naming == naming {
                    other == name
                } else {
                    vendor_part(e.naming, other)
                        .is_some_and(|part| Some(part) == vendor_part(naming, name))
                }
            })
        };
        let reserved = naming == Naming::Plain
            && RESERVED.iter().any(|r| r.as_bytes() == name)
            && !allowed.iter().any(|a| a.as_bytes() == name);
        if reserved || taken(&self) {
            return None;
        }
        self.entries[self.len()] = Entry {
            naming,
            name: (start as u16, name_len as u16),
            value: (at as u16, value.len() as u16),
        };
        self.count += 1;
        self.used = end as u16;
        Some(self)
    }

    fn slice(&self, range: (u16, u16)) -> &[u8] {
        &self.bytes[range.0 as usize..(range.0 + range.1) as usize]
    }

    /// The object's `Content-Type`.
    pub fn content_type(self, value: &str) -> Option<Options> {
        self.push(Naming::Plain, &["content-type"], value)
    }

    /// One entry of user metadata. The store returns it with the object, as
    /// `x-amz-meta-NAME` on S3 and `x-goog-meta-NAME` on Google Cloud Storage.
    pub fn metadata(self, name: &str, value: &str) -> Option<Options> {
        self.push(Naming::Vendor, &["meta-", name], value)
    }

    /// The storage class, in the store's own vocabulary.
    pub fn storage_class(self, value: &str) -> Option<Options> {
        self.push(Naming::Vendor, &["storage-class"], value)
    }

    /// Any other request header, by name and value as a client sent it:
    /// server-side encryption, `cache-control`, a checksum, a condition,
    /// and so on. Every one is signed. A name is sent in lower case. A
    /// value may hold any text but control characters other than a tab.
    ///
    /// Refused: a name that [`is_reserved`], one already given, and what
    /// does not fit. A header sent on several lines is given once, its
    /// values joined by `", "`, which means the same.
    pub fn header(self, name: &str, value: &str) -> Option<Options> {
        self.push(Naming::Plain, &[name], value)
    }

    /// A header of a client's request a relay sends on whole with
    /// [`S3::forward`](crate::s3::S3::forward): as [`Options::header`],
    /// and also `Range` and `x-amz-copy-source`, which every other call
    /// names itself and refuses in its options
    /// ([`SubmitError::BadRange`](crate::s3::SubmitError::BadRange)).
    pub fn forwarded(self, name: &str, value: &str) -> Option<Options> {
        self.push_allowing(Naming::Plain, &[name], value, &FORWARDED)
    }

    /// When `on` is true, send `x-amz-bypass-governance-retention: true` to
    /// override `GOVERNANCE` mode protections where permitted.
    pub fn bypass_governance_retention(self, on: bool) -> Option<Options> {
        if on {
            self.push(
                Naming::Plain,
                &["x-amz-bypass-governance-retention"],
                "true",
            )
        } else {
            Some(self)
        }
    }

    /// Send `x-amz-object-lock-mode` (`"GOVERNANCE"` or `"COMPLIANCE"`).
    pub fn object_lock_mode(self, mode: ObjectLockMode) -> Option<Options> {
        self.push(Naming::Plain, &["x-amz-object-lock-mode"], mode.as_str())
    }

    /// Send `x-amz-object-lock-retain-until-date` formatted as UTC ISO-8601.
    /// Returns `None` past `9999-12-31T23:59:59Z`
    /// ([`ISO8601_MAX_SECS`](crate::time::ISO8601_MAX_SECS)), which the
    /// format cannot say.
    pub fn object_lock_retain_until_date(self, unix_secs: u64) -> Option<Options> {
        if unix_secs > crate::time::ISO8601_MAX_SECS {
            return None;
        }
        let formatted = iso8601_utc(unix_secs);
        self.push(
            Naming::Plain,
            &["x-amz-object-lock-retain-until-date"],
            crate::text::written(&formatted),
        )
    }

    /// Send `x-amz-object-lock-legal-hold` (`"ON"` or `"OFF"`).
    pub fn object_lock_legal_hold(self, hold: LegalHold) -> Option<Options> {
        self.push(
            Naming::Plain,
            &["x-amz-object-lock-legal-hold"],
            hold.as_str(),
        )
    }

    /// The value of the header given by `name` in full, in lower case.
    /// Names given through [`Options::metadata`] or
    /// [`Options::storage_class`] are not found this way.
    pub(crate) fn plain(&self, name: &str) -> Option<&str> {
        self.entries[..self.len()]
            .iter()
            .find(|e| e.naming == Naming::Plain && self.slice(e.name) == name.as_bytes())
            .map(|e| crate::text::written(self.slice(e.value)))
    }

    /// Whether these options carry an `x-amz-checksum-*` value header (not one
    /// of the three that ask about checksums rather than carry one).
    pub(crate) fn carries_amz_checksum(&self) -> bool {
        self.entries[..self.len()].iter().any(|e| {
            let name = self.slice(e.name);
            e.naming == Naming::Plain
                && name.starts_with(b"x-amz-checksum-")
                && !matches!(
                    &name[b"x-amz-checksum-".len()..],
                    b"algorithm" | b"mode" | b"type"
                )
        })
    }

    /// Whether these options carry a payload integrity header (`content-md5`
    /// or an `x-amz-checksum-*` value header).
    pub(crate) fn carries_checksum(&self) -> bool {
        self.plain("content-md5").is_some() || self.carries_amz_checksum()
    }

    /// Each header as it goes on the wire: the vendor's prefix for names
    /// that take one, the name, and the value.
    pub(crate) fn headers<'a>(
        &'a self,
        vendor_prefix: &'static str,
    ) -> impl Iterator<Item = (&'static str, &'a str, &'a str)> {
        self.entries[..self.len()].iter().map(move |e| {
            let text = |range| crate::text::written(self.slice(range));
            let prefix = match e.naming {
                Naming::Plain => "",
                Naming::Vendor => vendor_prefix,
            };
            (prefix, text(e.name), text(e.value))
        })
    }
}

#[cfg(test)]
mod tests;
