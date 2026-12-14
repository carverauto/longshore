// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The log rewritten while the tier runs: when it has grown past its
//! bound, a new one is written that holds only what the tier keeps, and
//! is renamed over the old.
//!
//! The old log stays the true one until the rename: it hears everything,
//! as before, and a chunk it named is written again only when it has
//! been told. The new one is written beside it, under the temporary
//! name, in three stretches:
//!
//! - **Its base.** A cursor goes over the chunk table, a bounded part of
//!   it a poll, and says of each chunk the old log names what it keeps.
//!   What the old log is told meanwhile of a chunk the cursor has passed,
//!   the new one is told too. Both go into a chunk of the new log's own.
//! - **Level.** The cursor is through. A chunk the old log named when
//!   the cursor passed, whose block was gone already, is one the new log
//!   never named: when the old log has been told of each such chunk that
//!   it is free, the two logs say the same of every chunk.
//! - **Both.** From there every record is written to both files, the
//!   same bytes, and a chunk is free again when both have its record.
//!   So the new log, too, names no chunk that is written again; and when
//!   what it had in its own chunk is appended, it is renamed.
//!
//! Once the new log is the log, the directory it lies in is synced, so
//! that its name holds and the old log is gone for good; a step of that
//! which fails leaves the log as it is, in place and true either way.
//!
//! Killed at any point, the next start finds the old log or the new,
//! each whole and true. A step that fails leaves the old log in use,
//! and the next rewrite is tried when the log has grown some more. While
//! the rename is in flight nobody knows which log is in place: a write
//! to either that fails then is judged when the rename has ended.

use super::format::{seal, Entry, Header, RECORD_HEAD};
use super::logfile::{Step, Stop};
use super::relog::{Doubt, Phase};
use super::tell::{added, put};
use super::tier::{DiskState, Job};
use super::{Placement, Store};
use longshore_common::io::extents::Extents;
use longshore_common::io::{Io, OpenFlags};
use longshore_file::{File, FileError};

impl<P: Placement> Store<P> {
    /// One step of rewriting the log, if one is due or under way.
    pub(super) fn rewrite_pump<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        match log.re.phase {
            Phase::Idle => {
                let runs = tier.state == DiskState::Ready && log.step == Step::Run;
                let grown = log.re.most != 0 && log.off >= log.re.at;
                if runs && grown && log.stop == Stop::No && log.re.attempt < u32::MAX {
                    self.rewrite_begin(io);
                }
            }
            Phase::Base => {
                self.rewrite_base(io);
                self.rewrite_write(io, x);
            }
            Phase::Level => {
                self.rewrite_write(io, x);
                self.rewrite_level(io, x);
            }
            Phase::Both if log.re.fill > 0 || log.re.flying > 0 => self.rewrite_write(io, x),
            Phase::Both => match tier.files.rename(io, log.new_path(), log.path()) {
                Ok(ticket) => {
                    tier.jobs[ticket.index() as usize] = Job::Swap;
                    log.re.phase = Phase::Rename;
                }
                Err(_) => self.rewrite_give_up(io, x),
            },
            // The new log takes the old one's place when the log is next
            // looked at with no record in flight.
            Phase::Open
            | Phase::Head
            | Phase::Rename
            | Phase::Swap
            | Phase::DirOpen
            | Phase::DirSync
            | Phase::DirClose
            | Phase::Unmade
            | Phase::Drop => {}
        }
    }

    /// Begin a rewrite: make the new log, empty, under its temporary
    /// name.
    fn rewrite_begin<IO: Io>(&mut self, io: &mut IO) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        let flags = OpenFlags::NONE
            .with_write(true)
            .with_create(true)
            .with_empty(true);
        match tier.files.open(io, log.new_path(), flags) {
            Ok(ticket) => {
                tier.jobs[ticket.index() as usize] = Job::Rebase;
                log.re.attempt += 1;
                log.re.phase = Phase::Open;
                (log.re.half, log.re.fill, log.re.flying) = (0, 0, 0);
                (log.re.part, log.re.tail) = (false, None);
            }
            Err(_) => self.rewrite_failed(),
        }
    }

    /// A rewrite was given up: it is counted, and the next is tried
    /// when the log has grown by a quarter of its bound.
    pub(super) fn rewrite_failed(&mut self) {
        if let Some(log) = self.tier.as_mut().and_then(|tier| tier.log.as_mut()) {
            log.re.at = log.off + (log.re.most / 4).max(1);
            self.counts.log_rewrites_failed += 1;
        }
    }

    /// An operation of the new log's own ended: its making, its header,
    /// or an append from its own chunk.
    pub(super) fn rewrite_stepped<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        (file, result): (Option<File>, Result<u64, FileError>),
    ) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        log.re.flying = 0;
        if log.re.file.is_none() {
            log.re.file = file;
        }
        match (log.re.phase, result) {
            // The file could not be made: there is none to close.
            (Phase::Open, Err(_)) => {
                log.re.phase = Phase::Idle;
                self.rewrite_failed();
            }
            // Given up while it was being made: closed, if it was made.
            (Phase::Unmade, _) => {
                log.re.phase = Phase::Idle;
                if let Some(made) = log.re.file.take() {
                    self.rewrite_close(io, made);
                }
            }
            (Phase::Open, Ok(_)) => {
                let (Some(new), Some(buffer)) = (log.re.file, log.re.buffer) else {
                    return self.rewrite_give_up(io, x);
                };
                Header {
                    shape: tier.shape,
                    boot: log.boot,
                    owner: log.owner,
                }
                .put(io.buf(buffer.buf()));
                let len = Header::LEN as u32;
                match tier.files.write_at(io, x, new, (buffer, 0, len), 0) {
                    Ok(ticket) => {
                        tier.jobs[ticket.index() as usize] = Job::Rebase;
                        log.re.phase = Phase::Head;
                        // From the first half: the second is filled next.
                        (log.re.flying, log.re.half) = (Header::LEN, 1);
                    }
                    Err(_) => self.rewrite_give_up(io, x),
                }
            }
            (Phase::Head, Ok(_)) => {
                (log.re.phase, log.re.off) = (Phase::Base, Header::LEN as u64);
                tier.disk.unpass();
                self.rewrite_pump(io, x);
            }
            (Phase::Head | Phase::Base | Phase::Level | Phase::Both, Err(_)) => {
                self.rewrite_give_up(io, x);
            }
            // The last of its own, with the rename in flight or done.
            (Phase::Rename, Err(why)) => log.re.doubt = Doubt::New(why),
            (Phase::Swap, Err(why)) => self.log_failed(io, x, why),
            (
                Phase::Base
                | Phase::Level
                | Phase::Both
                | Phase::Rename
                | Phase::Swap
                | Phase::Drop,
                Ok(_),
            )
            | (Phase::Idle | Phase::DirOpen | Phase::DirSync | Phase::DirClose, _)
            | (Phase::Drop, Err(_)) => self.rewrite_pump(io, x),
        }
    }

    /// Say what the chunks at the cursor keep, into the new log's own
    /// chunk: of as many chunks as a poll is given, and as the chunk has
    /// room for. A chunk there is nothing to say of is passed as it is
    /// met, so that a rewrite is never left with nothing in flight and
    /// chunks still to pass.
    fn rewrite_base<IO: Io>(&mut self, io: &mut IO) {
        let block = self.cfg.block() as usize;
        let mut told = 0;
        // The cursor passes each chunk once.
        for _ in 0..=self.cfg.disk() {
            let Some(tier) = self.tier.as_mut() else {
                return;
            };
            let Some(log) = tier.log.as_mut() else {
                return;
            };
            let Some(buffer) = log.re.buffer else {
                return;
            };
            let Some(at) = tier.disk.cursor() else {
                log.re.phase = Phase::Level;
                return;
            };
            let Some(chunk) = at else {
                tier.disk.pass(false);
                continue;
            };
            if told == log.re.scan {
                return;
            }
            told += 1;
            let path = self.paths.get(chunk.path);
            let named = Entry::Path {
                slot: chunk.path,
                size: path.size,
                origin: path.origin,
                etag: path.etag(),
                key: self.paths.key(chunk.path),
                heads: self.paths.heads(chunk.path),
            };
            let entries = [named, added(tier.disk.passed(), &chunk)];
            let entries = &entries[usize::from(path.named == log.re.attempt)..];
            let (from, room) = (log.re.at(block), log.re.room(block));
            let Some(written) = put(&mut io.buf(buffer.buf())[from..from + room], entries) else {
                return;
            };
            log.re.fill += written;
            self.paths.get_mut(chunk.path).named = log.re.attempt;
            tier.disk.pass(true);
        }
    }

    /// Append what is in the new log's own chunk, if it is not being
    /// appended.
    pub(super) fn rewrite_write<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        let (Some(file), Some(buffer)) = (log.re.file, log.re.buffer) else {
            return;
        };
        if log.re.fill == 0 || log.re.flying > 0 {
            return;
        }
        let (from, len) = (
            log.re.half * (self.cfg.block() as usize / 2),
            RECORD_HEAD + log.re.fill,
        );
        seal(&mut io.buf(buffer.buf())[from..from + len]);
        // Behind what was appended before; or, for the last of its own,
        // where room was left for it.
        let reserved = log.re.tail.take();
        let at = reserved.unwrap_or(log.re.off);
        let range = (buffer, from as u32, len as u32);
        match tier.files.write_at(io, x, file, range, at) {
            Ok(ticket) => {
                tier.jobs[ticket.index() as usize] = Job::Rebase;
                (log.re.flying, log.re.fill, log.re.half) = (len, 0, 1 - log.re.half);
                if reserved.is_none() {
                    log.re.off += len as u64;
                }
            }
            Err(_) => self.rewrite_give_up(io, x),
        }
    }

    /// When the two logs say the same of every chunk, and nothing waits
    /// to be appended to the old one alone: every record goes to both
    /// from here, behind what the new log still has in its own chunk.
    pub(super) fn rewrite_level<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        if log.re.phase != Phase::Level || log.fill != 0 || tier.disk.unbased() != 0 {
            return;
        }
        log.re.phase = Phase::Both;
        // What is in its own chunk still goes first: room is left for it.
        if log.re.fill > 0 {
            log.re.tail = Some(log.re.off);
            log.re.off += (RECORD_HEAD + log.re.fill) as u64;
        }
        // That is appended now, or with nothing of its own left the new
        // log is renamed.
        self.rewrite_pump(io, x);
    }
}

#[cfg(test)]
#[path = "rewrite_tests.rs"]
mod tests;
