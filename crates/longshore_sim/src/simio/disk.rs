// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The adapter from Longshore's file operations to the simulated disk of
//! `ultrastate_sim`: it takes an operation's paths and buffers out of the
//! pool, hands the disk the operation's number and the world's chooser, and
//! turns what the disk returns into a count or one of Linux's error numbers.

use super::Virtual;
use longshore_common::io::files::{span_at, STATX_SIZE};
use longshore_common::io::posix::errno::linux::{
    EBADF, EBUSY, EEXIST, EINVAL, EIO, EISDIR, ENAMETOOLONG, ENOENT, ENOSPC, ENOTDIR, ENOTEMPTY,
    EOPNOTSUPP,
};
use longshore_common::io::{count_result, Limits, Op};
use ultrastate_sim::{Chooser, Disk, DiskError, Gather, OpenFlags, Status};

/// Linux's error number for `e`, negated, as a completion carries it.
pub(super) const fn errno(e: DiskError) -> i32 {
    -match e {
        DiskError::BadHandle => EBADF,
        DiskError::Invalid => EINVAL,
        DiskError::Io => EIO,
        DiskError::IsDirectory => EISDIR,
        DiskError::NotFound => ENOENT,
        DiskError::NoSpace => ENOSPC,
        DiskError::NotSupported => EOPNOTSUPP,
        DiskError::Busy => EBUSY,
        DiskError::Exists => EEXIST,
        DiskError::NameTooLong => ENAMETOOLONG,
        DiskError::NotDirectory => ENOTDIR,
        DiskError::NotEmpty => ENOTEMPTY,
    }
}

/// A completion's result: 0 for success without a count.
fn done(r: Result<(), DiskError>) -> i32 {
    r.map_or_else(errno, |()| 0)
}

/// A completion's result: the count of bytes.
fn counted(r: Result<usize, DiskError>) -> i32 {
    r.map_or_else(errno, count_result)
}

/// The disk's flags for Longshore's: `dsync` makes each write durable and
/// `direct` enforces sector alignment on offsets, lengths, and buffers.
fn flags(f: longshore_common::io::OpenFlags) -> OpenFlags {
    OpenFlags::NONE
        .with_read(f.read())
        .with_write(f.write())
        .with_create(f.create())
        .with_exclusive(f.exclusive())
        .with_truncate(f.empty())
        .with_directory(f.directory())
        .with_durable(f.dsync())
        .with_direct(f.direct())
}

/// The spans of a gathered write: `count` entries of the list at `at` of
/// the pool, each read when the write takes place.
struct Spans<'a> {
    pool: &'a [u8],
    limits: &'a Limits,
    at: usize,
    count: u32,
}

impl Gather for Spans<'_> {
    fn pieces(&self) -> usize {
        self.count as usize
    }

    fn piece(&self, i: usize) -> &[u8] {
        let (buf, off, len) = span_at(self.pool, self.at, i as u32);
        &self.pool[self.limits.range(buf, off, len)]
    }
}

/// What `statx(2)` fills in for `s`, on a disk of `sector_size`-byte
/// sectors.
fn statx(s: Status, sector_size: u32) -> [u8; STATX_SIZE] {
    let mut raw = [0u8; STATX_SIZE];
    let mode: u16 = if s.is_dir() { 0o040755 } else { 0o100644 };
    raw[0..4].copy_from_slice(&0x07ffu32.to_le_bytes());
    raw[4..8].copy_from_slice(&sector_size.max(4096).to_le_bytes());
    raw[16..20].copy_from_slice(&s.links().to_le_bytes());
    raw[28..30].copy_from_slice(&mode.to_le_bytes());
    raw[32..40].copy_from_slice(&s.ino().to_le_bytes());
    raw[40..48].copy_from_slice(&s.size().to_le_bytes());
    raw[48..56].copy_from_slice(&s.size().div_ceil(512).to_le_bytes());
    raw
}

impl Virtual {
    /// Runs the file operation `op`, numbered `n` when it was submitted, on
    /// the disk; `-ENOENT` without one.
    pub(super) fn sim_file_op(&mut self, op: &Op, pool: &mut [u8], limits: &Limits, n: u64) -> i32 {
        let Some(disk) = self.disk.as_mut() else {
            return -ENOENT;
        };
        let rng = &mut self.rng;
        match *op {
            Op::FileRead { .. } | Op::FileWrite { .. } | Op::FileWriteSpans { .. } => {
                data_op(disk, rng, op, pool, limits, n)
            }
            Op::FileOpen { .. }
            | Op::FileClose { .. }
            | Op::FileSync { .. }
            | Op::FileReserve { .. }
            | Op::FilePunch { .. } => slot_op(disk, rng, op, pool, limits, n),
            Op::FileStatus { .. }
            | Op::FileRename { .. }
            | Op::FileUnlink { .. }
            | Op::FileMkdir { .. } => path_op(disk, op, pool, limits, n),
            Op::Connect { .. }
            | Op::ConnectUnix { .. }
            | Op::ConnectUdp { .. }
            | Op::Accept { .. }
            | Op::ArmedAccept { .. }
            | Op::ArmedRecv { .. }
            | Op::ArmedRecvZc { .. }
            | Op::Send { .. }
            | Op::SendZc { .. }
            | Op::Recv { .. }
            | Op::RecvNow { .. }
            | Op::Shutdown { .. }
            | Op::Close { .. }
            | Op::AwaitWake
            | Op::ReadFile { .. }
            | Op::Timeout { .. }
            | Op::Cancel { .. } => -EINVAL,
        }
    }
}

/// Runs `op`, numbered `n`, a read or a write of an open slot.
fn data_op(
    disk: &mut Disk,
    rng: &mut Chooser,
    op: &Op,
    pool: &mut [u8],
    limits: &Limits,
    n: u64,
) -> i32 {
    match *op {
        Op::FileRead {
            slot,
            buf,
            off,
            len,
            file_off,
        } => {
            let into = &mut pool[limits.range(buf, off, len)];
            counted(disk.read(slot.get(), file_off, into, n, rng))
        }
        Op::FileWrite {
            slot,
            buf,
            off,
            len,
            file_off,
        } => {
            let bytes = &pool[limits.range(buf, off, len)];
            counted(disk.write(slot.get(), file_off, bytes, n, rng))
        }
        Op::FileWriteSpans {
            slot,
            list,
            list_off,
            count,
            file_off,
            ..
        } => {
            let spans = Spans {
                pool,
                limits,
                at: limits.range(list, list_off, count * 12).start,
                count,
            };
            counted(disk.write_gather(slot.get(), file_off, &spans, n, rng))
        }
        Op::Connect { .. }
        | Op::ConnectUnix { .. }
        | Op::ConnectUdp { .. }
        | Op::Accept { .. }
        | Op::ArmedAccept { .. }
        | Op::ArmedRecv { .. }
        | Op::ArmedRecvZc { .. }
        | Op::Send { .. }
        | Op::SendZc { .. }
        | Op::Recv { .. }
        | Op::RecvNow { .. }
        | Op::Shutdown { .. }
        | Op::Close { .. }
        | Op::AwaitWake
        | Op::ReadFile { .. }
        | Op::Timeout { .. }
        | Op::Cancel { .. }
        | Op::FileOpen { .. }
        | Op::FileClose { .. }
        | Op::FileSync { .. }
        | Op::FileReserve { .. }
        | Op::FilePunch { .. }
        | Op::FileStatus { .. }
        | Op::FileRename { .. }
        | Op::FileUnlink { .. }
        | Op::FileMkdir { .. } => -EINVAL,
    }
}

/// Runs `op`, numbered `n`, an operation on an open slot that moves no
/// bytes: open, close, sync, reserve and punch.
fn slot_op(
    disk: &mut Disk,
    rng: &mut Chooser,
    op: &Op,
    pool: &[u8],
    limits: &Limits,
    n: u64,
) -> i32 {
    match *op {
        Op::FileOpen {
            slot,
            path_buf,
            path_off,
            path_len,
            flags: f,
        } => {
            let path = &pool[limits.range(path_buf, path_off, path_len)];
            done(disk.open(slot.get(), path, flags(f), n))
        }
        Op::FileClose { slot } => done(disk.close(slot.get(), n)),
        Op::FileSync { slot, datasync } => {
            if datasync {
                done(disk.datasync(slot.get(), n, rng))
            } else {
                done(disk.sync(slot.get(), n, rng))
            }
        }
        Op::FileReserve {
            slot,
            file_off,
            len,
            keep_size,
        } => done(disk.reserve(slot.get(), file_off, len, keep_size, n, rng)),
        Op::FilePunch {
            slot,
            file_off,
            len,
        } => done(disk.punch(slot.get(), file_off, len, n, rng)),
        Op::Connect { .. }
        | Op::ConnectUnix { .. }
        | Op::ConnectUdp { .. }
        | Op::Accept { .. }
        | Op::ArmedAccept { .. }
        | Op::ArmedRecv { .. }
        | Op::ArmedRecvZc { .. }
        | Op::Send { .. }
        | Op::SendZc { .. }
        | Op::Recv { .. }
        | Op::RecvNow { .. }
        | Op::Shutdown { .. }
        | Op::Close { .. }
        | Op::AwaitWake
        | Op::ReadFile { .. }
        | Op::Timeout { .. }
        | Op::Cancel { .. }
        | Op::FileRead { .. }
        | Op::FileWrite { .. }
        | Op::FileWriteSpans { .. }
        | Op::FileStatus { .. }
        | Op::FileRename { .. }
        | Op::FileUnlink { .. }
        | Op::FileMkdir { .. } => -EINVAL,
    }
}

/// Runs `op`, numbered `n`, a file operation that names paths rather than
/// an open slot.
fn path_op(disk: &mut Disk, op: &Op, pool: &mut [u8], limits: &Limits, n: u64) -> i32 {
    match *op {
        Op::FileStatus {
            path_buf,
            path_off,
            path_len,
            out_buf,
            out_off,
        } => {
            let path = &pool[limits.range(path_buf, path_off, path_len)];
            match disk.status(path, n) {
                Ok(s) => {
                    let raw = statx(s, disk.config().sector_size());
                    pool[limits.range(out_buf, out_off, STATX_SIZE as u32)].copy_from_slice(&raw);
                    0
                }
                Err(e) => errno(e),
            }
        }
        Op::FileRename {
            old_buf,
            old_off,
            old_len,
            new_buf,
            new_off,
            new_len,
        } => {
            let from = &pool[limits.range(old_buf, old_off, old_len)];
            let to = &pool[limits.range(new_buf, new_off, new_len)];
            done(disk.rename(from, to, n))
        }
        Op::FileUnlink {
            path_buf,
            path_off,
            path_len,
        } => done(disk.remove(&pool[limits.range(path_buf, path_off, path_len)], n)),
        Op::FileMkdir {
            path_buf,
            path_off,
            path_len,
        } => done(disk.make_dir(&pool[limits.range(path_buf, path_off, path_len)], n)),
        Op::Connect { .. }
        | Op::ConnectUnix { .. }
        | Op::ConnectUdp { .. }
        | Op::Accept { .. }
        | Op::ArmedAccept { .. }
        | Op::ArmedRecv { .. }
        | Op::ArmedRecvZc { .. }
        | Op::Send { .. }
        | Op::SendZc { .. }
        | Op::Recv { .. }
        | Op::RecvNow { .. }
        | Op::Shutdown { .. }
        | Op::Close { .. }
        | Op::AwaitWake
        | Op::ReadFile { .. }
        | Op::Timeout { .. }
        | Op::Cancel { .. }
        | Op::FileOpen { .. }
        | Op::FileClose { .. }
        | Op::FileRead { .. }
        | Op::FileWrite { .. }
        | Op::FileWriteSpans { .. }
        | Op::FileSync { .. }
        | Op::FileReserve { .. }
        | Op::FilePunch { .. } => -EINVAL,
    }
}
