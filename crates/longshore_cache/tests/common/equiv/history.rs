// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The origin's history: every version each key held, absent included,
//! and from when to when, by the harness's step and the backend's clock.
//! It is read off the origin itself after each of its completions, so a
//! write through the cache, one around it and one the origin applied
//! without answering are all in it, in the order the origin took them.

use super::oracle::tag;
use longshore_http_client::server::Server;

/// A moment of the run: the harness's step, and the backend's clock.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Stamp {
    pub step: u64,
    pub ns: u64,
}

/// What the origin says of every object besides its own lines.
pub const LAST_MODIFIED: (&str, &str) = ("Last-Modified", "Wed, 21 Oct 2015 07:28:00 GMT");

/// One version of a key: its bytes, or absent; held from `from` until
/// `to`, the moment the next version was found (`None`: it still is).
pub struct Held {
    pub body: Option<Vec<u8>>,
    /// The ETag the origin gives it.
    pub etag: String,
    /// The header lines that describe it, as the origin answers about it:
    /// its modification time, then those its write carried, in order; and
    /// those it answered with since its restart stored it again without
    /// them. Either is the version described.
    pub lines: Vec<Vec<(String, String)>>,
    pub from: Stamp,
    pub to: Option<Stamp>,
}

impl Held {
    /// Whether it was held at some moment of a step at or after `step`.
    pub fn held_since(&self, step: u64) -> bool {
        self.to.is_none_or(|to| to.step >= step)
    }

    /// Whether it was held at some moment of the backend's clock at or
    /// after `ns`.
    pub fn held_since_ns(&self, ns: u64) -> bool {
        self.to.is_none_or(|to| to.ns >= ns)
    }
}

/// Whether two versions are one. Every write the harness makes is of
/// bytes of their own, so the length and the bytes at both ends tell
/// them apart without comparing every byte after every completion.
fn same(a: Option<&[u8]>, b: Option<&[u8]>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            let (len, n) = (a.len(), a.len().min(32));
            len == b.len() && a[..n] == b[..n] && a[len - n..] == b[len - n..]
        }
        (None, Some(_)) | (Some(_), None) => false,
    }
}

/// The versions of each key of the run.
pub struct History {
    keys: Vec<Vec<Held>>,
    /// The lines each body was written with, by its ETag: of the PUTs
    /// through the cache. A body written around it has none.
    written: Vec<(String, Vec<(String, String)>)>,
}

impl History {
    pub fn new(keys: usize) -> History {
        History {
            keys: (0..keys).map(|_| Vec::new()).collect(),
            written: Vec::new(),
        }
    }

    /// `body` is written with the header lines `lines`.
    pub fn written_with(&mut self, body: &[u8], lines: Vec<(String, String)>) {
        self.written.push((tag(body), lines));
    }

    /// The versions of key `k`, oldest first.
    pub fn versions(&self, k: usize) -> &[Held] {
        &self.keys[k]
    }

    /// The bytes key `k` holds now; `None`: it is absent.
    pub fn current(&self, k: usize) -> Option<&[u8]> {
        self.keys[k].last().and_then(|h| h.body.as_deref())
    }

    /// Key `k` holds `body` from `now`, if that is another version.
    pub fn record(&mut self, k: usize, body: Option<&[u8]>, now: Stamp) {
        let versions = &mut self.keys[k];
        if let Some(last) = versions.last_mut() {
            if same(last.body.as_deref(), body) {
                return;
            }
            last.to = Some(now);
        }
        let etag = body.map(tag).unwrap_or_default();
        let given = self.written.iter().find(|(e, _)| *e == etag);
        let (name, value) = LAST_MODIFIED;
        let lines = vec![core::iter::once((name.to_string(), value.to_string()))
            .chain(given.into_iter().flat_map(|(_, l)| l.iter().cloned()))
            .collect()];
        versions.push(Held {
            body: body.map(<[u8]>::to_vec),
            etag,
            lines,
            from: now,
            to: None,
        });
    }

    /// The origin stored key `k`'s version again, as bytes only: from now
    /// on it describes it by its modification time alone.
    pub fn stored_again(&mut self, k: usize) {
        if let Some(last) = self.keys[k].last_mut() {
            let (name, value) = LAST_MODIFIED;
            last.lines.push(vec![(name.to_string(), value.to_string())]);
        }
    }

    /// Read each key's object off `server`, the keys named as `names`.
    pub fn poll(&mut self, server: &Server, names: &[&str], now: Stamp) {
        for (k, name) in names.iter().enumerate() {
            let body = server.object(&format!("/{name}"));
            self.record(k, body, now);
        }
    }

    /// Whether key `k` took another version after `from` and by `to`.
    pub fn changed_within(&self, k: usize, from: Stamp, to: Stamp) -> bool {
        self.keys[k]
            .iter()
            .any(|h| h.from.step > from.step && h.from.step <= to.step)
    }

    /// The step from which key `k` held `body` (absent for `None`), the
    /// latest such version that came by `by` and not before `since`.
    pub fn appeared(&self, k: usize, body: Option<&[u8]>, since: u64, by: u64) -> Option<u64> {
        self.keys[k]
            .iter()
            .rev()
            .filter(|h| h.from.step >= since && h.from.step <= by)
            .find(|h| same(h.body.as_deref(), body))
            .map(|h| h.from.step)
    }

    /// Key `k`'s versions, for a report: each one's size and span.
    pub fn describe(&self, k: usize) -> String {
        let one = |h: &Held| {
            let size = h
                .body
                .as_ref()
                .map_or("absent".into(), |b| b.len().to_string());
            let to =
                h.to.map_or("now".into(), |t| format!("{}@{}ns", t.step, t.ns));
            format!(
                "{size} {} {}@{}ns..{to} ({} lines)",
                h.etag,
                h.from.step,
                h.from.ns,
                h.lines.iter().map(Vec::len).max().unwrap_or(0)
            )
        };
        self.keys[k].iter().map(one).collect::<Vec<_>>().join("; ")
    }
}
