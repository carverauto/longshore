// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The cache's own access keys, and what each may read and write.
//!
//! The cache is its own trust domain: SigV4 is an HMAC, so it can check
//! only signatures made with secrets it holds. [`Keys`] holds a table of
//! them, each with grants of origins and key prefixes, in arrays made once
//! at their full size. It is loaded at build ([`Keys::load`]) and reread
//! from its file on the backend's clock, through `Io` file reads, as the
//! origin's store rereads its credentials: a read that fails or does not
//! parse keeps the table as it was; a file that parses replaces it whole,
//! so a key removed from the file is refused from the next reread on.
//!
//! # The key file
//!
//! One key a line: its access key id, its secret, and its grants, words
//! separated by spaces or tabs. Blank lines, and lines whose first word
//! starts with `#`, are skipped.
//!
//! ```text
//! # id                  secret                                    grants
//! AKIACACHEREADER00001  wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY  0:r: 1:r:tables/
//! AKIACACHEWRITER00001  je7MtGbClwBF/2Zp9Utk/h3yCo8nvbEXAMPLEKEY  0:rw:ingest/ 0:-:ingest/private/
//! ```
//!
//! A grant is `ORIGIN:RIGHTS:PREFIX`: the origin's number, `r`, `w`, `rw`
//! or `-` for nothing, and the key prefix it covers, empty for the whole
//! origin, with `%XX` for any byte (a space, `%` itself). For a key and
//! an origin, the grant with the longest prefix of the object's key
//! decides, so `-` takes back part of what a shorter prefix gave; with no
//! such grant, nothing is allowed. An id is printable ASCII without `/`,
//! `,`, `=` or `#`; a secret is printable ASCII. A key or a grant given
//! twice, a word out of form, or more than the table holds refuses the
//! whole file.
//!
//! ```text
//! KeysConfig::plan(limits, sizes)            once: the Limits with the table's share
//! Keys::new(config, &limits, region, file)   once: both tables
//! keys.load(text)                            at build: the file as the program read it
//! keys.poll(&mut io, now_ns)                 start a reread when it is due
//! keys.on_completion(&mut io, c)             route: false means "not mine"
//! keys.verify(&head, buf, io.unix_secs())    which key signed a request
//! keys.allows(signer, origin, key, write)    and whether it may
//! ```

use crate::audit::Broken;
use longshore_common::io::{BufId, FileId, Limits};
use longshore_http_client::head::RequestHead;
use longshore_s3::sigv4::verify::{claim, verify, Received, VerifyError};

mod parse;
mod reread;
mod sizes;
mod table;

pub use sizes::{KeysConfig, KeysPlanError, KeysSizes};
use table::Table;

/// The service a request to the cache is signed for.
const SERVICE: &str = "s3";

/// What a request with an unknown key is verified with, so that it takes
/// as long as one with a known key.
const DECOY: &str = "longshore-cache-decoy-secret-0000000000000";

/// Why a key file was not read into the table.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyFault {
    /// A key with no secret.
    Line,
    /// An id out of form or longer than the table holds.
    Id,
    /// A secret out of form or longer than the table holds.
    Secret,
    /// A grant out of form.
    Grant,
    /// A prefix longer than the table holds.
    Prefix,
    /// More keys than the table holds.
    Keys,
    /// More grants for one key than the table holds.
    Grants,
    /// A key, or a key's grant of one origin and prefix, given twice.
    Twice,
    /// The file could not be read, or filled the whole read and may have
    /// been cut short.
    Unread,
}

/// A key file refused: what, and on which line (0 for the file as a
/// whole).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyFileError {
    line: u32,
    fault: KeyFault,
}

impl KeyFileError {
    pub(crate) const fn new(line: u32, fault: KeyFault) -> KeyFileError {
        KeyFileError { line, fault }
    }

    /// The line, from 1, or 0 for the file as a whole.
    #[must_use]
    pub const fn line(&self) -> u32 {
        self.line
    }

    /// What was wrong.
    #[must_use]
    pub const fn fault(&self) -> KeyFault {
        self.fault
    }
}

/// Why a request was refused. The client is told the status and nothing
/// of why.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    /// Not signed by a key of the table, or not as SigV4 signs: 403.
    Denied,
    /// Signed in a style not served (presigned, `aws-chunked`, SigV2 or
    /// SigV4a): 501.
    NotServed,
}

impl Refusal {
    /// The status the client is answered.
    #[must_use]
    pub const fn status(self) -> u16 {
        match self {
            Refusal::Denied => 403,
            Refusal::NotServed => 501,
        }
    }
}

/// The key that signed a request, for [`Keys::allows`]. It names the
/// table it was found in: once the table is replaced by a reread, it
/// allows nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Signer {
    key: u32,
    generation: u32,
}

/// What a key table has done since it was made.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct KeysCounts {
    rereads: u64,
    changes: u64,
    failures: u64,
}

impl KeysCounts {
    /// Reads of the file that parsed, whether or not it had changed.
    #[must_use]
    pub const fn rereads(&self) -> u64 {
        self.rereads
    }

    /// Times the table was replaced, by a load or a reread that changed it.
    #[must_use]
    pub const fn changes(&self) -> u64 {
        self.changes
    }

    /// Reads that failed or did not parse, and reads that could not be
    /// submitted; the table was kept each time.
    #[must_use]
    pub const fn failures(&self) -> u64 {
        self.failures
    }
}

/// When the file is read next.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Reread {
    /// At this time on the backend's clock.
    Idle { at: u64 },
    /// A read is in flight.
    Reading,
}

/// The cache's access keys and their grants: verifies requests and says
/// what their keys may do.
pub struct Keys {
    sizes: KeysSizes,
    /// The table in use, and the one a reread is read into.
    tables: [Table; 2],
    live: usize,
    generation: u32,
    region: Box<str>,
    file: FileId,
    buf: BufId,
    read_len: u32,
    state: Reread,
    counts: KeysCounts,
    last_failure: Option<KeyFileError>,
}

impl Keys {
    /// Both tables of a key table planned as `config`, on a backend built
    /// from `limits`, for requests signed for `region`, its keys read from
    /// `file` (named with `Io::register_file`). It holds no key until
    /// [`Keys::load`] or the first read, which [`Keys::poll`] starts at
    /// once.
    #[must_use]
    pub fn new(config: KeysConfig, limits: &Limits, region: &str, file: FileId) -> Keys {
        Keys {
            sizes: config.sizes,
            tables: [Table::new(config.sizes), Table::new(config.sizes)],
            live: 0,
            generation: 0,
            region: region.into(),
            file,
            buf: BufId::new(config.buf),
            // A program that changed the buffers' size after the plan
            // reads no more than they hold.
            read_len: config.read_len.min(limits.buffer_size()),
            state: Reread::Idle { at: 0 },
            counts: KeysCounts::default(),
            last_failure: None,
        }
    }

    /// Read `text`, a key file as the program read it, into the table. On
    /// an error the table is kept as it was.
    pub fn load(&mut self, text: &[u8]) -> Result<(), KeyFileError> {
        let spare = 1 - self.live;
        parse::parse(text, &mut self.tables[spare])?;
        self.adopt(spare);
        Ok(())
    }

    /// Use the spare table, if it differs from the one in use.
    fn adopt(&mut self, spare: usize) {
        if !self.tables[spare].same(&self.tables[self.live]) {
            self.live = spare;
            self.generation = self.generation.wrapping_add(1);
            self.counts.changes += 1;
        }
    }

    /// Which key of the table signed the request whose head `head` was
    /// parsed from `buf`, at `now_unix_secs` (the backend's `unix_secs`).
    /// A request with an unknown key is verified all the same, with a
    /// secret no key has, and refused.
    pub fn verify(
        &self,
        head: &RequestHead,
        buf: &[u8],
        now_unix_secs: u64,
    ) -> Result<Signer, Refusal> {
        let received = Received::new(head, buf);
        let claimed = claim(&received).map_err(refusal)?;
        let table = &self.tables[self.live];
        let key = table.find(claimed.access_key().as_bytes());
        let secret = key
            .and_then(|k| core::str::from_utf8(table.secret(k)).ok())
            .unwrap_or(DECOY);
        let verified = verify(
            &received,
            &claimed,
            secret,
            &self.region,
            SERVICE,
            now_unix_secs,
        );
        match (key, verified) {
            (Some(k), Ok(())) => Ok(Signer {
                key: k as u32,
                generation: self.generation,
            }),
            (None, Ok(())) => Err(Refusal::Denied),
            (_, Err(e)) => Err(refusal(e)),
        }
    }

    /// Whether `signer` may read, or write, `object_key` of origin
    /// `origin` (for a listing, the prefix listed): as its grant with the
    /// longest prefix of `object_key` in that origin says, and not at all
    /// with none, or once the table it was found in has been replaced.
    #[must_use]
    pub fn allows(&self, signer: Signer, origin: u16, object_key: &[u8], write: bool) -> bool {
        let table = &self.tables[self.live];
        signer.generation == self.generation
            && (signer.key as usize) < table.len()
            && table.allows(signer.key as usize, origin, object_key, write)
    }

    /// Keys in the table in use.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tables[self.live].len()
    }

    /// Whether the table in use holds no key.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// What the table has done.
    #[must_use]
    pub const fn counts(&self) -> KeysCounts {
        self.counts
    }

    /// Why the latest read that failed did, if one has.
    #[must_use]
    pub const fn last_failure(&self) -> Option<KeyFileError> {
        self.last_failure
    }

    /// Whether a read of the file is in flight: a cache that stops waits
    /// for it, and polls the table no more.
    #[must_use]
    pub const fn reading(&self) -> bool {
        matches!(self.state, Reread::Reading)
    }

    /// Whether the table's books agree: each table's keys within its
    /// slots and bounds, and no key or grant twice.
    pub fn audit(&self) -> Result<(), Broken> {
        match self.tables.iter().find_map(Table::broken) {
            Some(what) => Err(Broken::new(what)),
            None => Ok(()),
        }
    }
}

/// What the client is told of a verification that failed.
const fn refusal(e: VerifyError) -> Refusal {
    match e {
        VerifyError::NotServed => Refusal::NotServed,
        VerifyError::Unsigned
        | VerifyError::Malformed
        | VerifyError::TooLarge
        | VerifyError::MissingHeader
        | VerifyError::WrongScope
        | VerifyError::BadDate
        | VerifyError::Stale
        | VerifyError::Mismatch => Refusal::Denied,
    }
}

#[cfg(test)]
#[path = "keys/keys_tests.rs"]
mod tests;
