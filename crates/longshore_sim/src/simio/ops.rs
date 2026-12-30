// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Operation dispatch for [`Virtual`], delegated to `ultrastate_sim::Sockets`
//! and `ultrastate_sim::Disk`.

use super::*;

impl Virtual {
    pub(super) fn attempt_op(
        &mut self,
        op: &Op,
        pool: &mut [u8],
        limits: &Limits,
        file_op_num: u64,
    ) -> Option<i32> {
        match *op {
            Op::Timeout { .. }
            | Op::AwaitWake
            | Op::Cancel { .. }
            | Op::ConnectUnix { .. }
            | Op::ArmedAccept { .. }
            | Op::ArmedRecv { .. }
            | Op::ArmedRecvZc { .. } => unreachable!("resolved before this"),
            Op::Connect { sock, addr } => self.sim_connect(sock, addr),
            Op::ReadFile {
                file,
                buf,
                off,
                len,
            } => self.sim_read_file(file, pool, limits.range(buf, off, len), len),
            Op::ConnectUdp { sock, addr } => self.sim_connect_udp(sock, addr),
            Op::Accept { listener, sock } => self.sim_accept(listener, sock),
            Op::SendZc { sock, .. } if self.is_unix(sock) => {
                Some(-longshore_common::io::EOPNOTSUPP)
            }
            Op::Send {
                sock,
                buf,
                off,
                len,
                ..
            }
            | Op::SendZc {
                sock,
                buf,
                off,
                len,
            } => self.dispatch_send(sock, pool, limits, (buf, off, len)),
            Op::Recv {
                sock,
                buf,
                off,
                len,
            }
            | Op::RecvNow {
                sock,
                buf,
                off,
                len,
            } => {
                let no_wait = matches!(op, Op::RecvNow { .. });
                self.dispatch_recv(sock, pool, limits, (buf, off, len), no_wait)
            }
            Op::Shutdown { sock, how } => self.sim_shutdown(sock, how),
            Op::Close { sock } => self.sim_close(sock),
            Op::FileOpen { .. }
            | Op::FileClose { .. }
            | Op::FileRead { .. }
            | Op::FileWrite { .. }
            | Op::FileWriteSpans { .. }
            | Op::FileSync { .. }
            | Op::FileReserve { .. }
            | Op::FilePunch { .. }
            | Op::FileStatus { .. }
            | Op::FileRename { .. }
            | Op::FileUnlink { .. }
            | Op::FileMkdir { .. } => Some(self.sim_file_op(op, pool, limits, file_op_num)),
        }
    }

    fn dispatch_send(
        &mut self,
        sock: Sock,
        pool: &[u8],
        limits: &Limits,
        span: (BufId, u32, u32),
    ) -> Option<i32> {
        if self.is_udp(sock) {
            self.sim_udp_send(sock, pool, limits, span)
        } else {
            self.sim_send(sock, pool, limits, span)
        }
    }

    fn dispatch_recv(
        &mut self,
        sock: Sock,
        pool: &mut [u8],
        limits: &Limits,
        span: (BufId, u32, u32),
        no_wait: bool,
    ) -> Option<i32> {
        if self.is_udp(sock) {
            self.sim_udp_recv(sock, pool, limits, span, no_wait)
        } else {
            self.sim_recv(sock, pool, limits, span, no_wait)
        }
    }

    fn sim_read_file(
        &self,
        file: FileId,
        pool: &mut [u8],
        dst: core::ops::Range<usize>,
        len: u32,
    ) -> Option<i32> {
        match &self.files[file.get() as usize] {
            None => Some(-ENOENT),
            Some(data) => {
                let n = data.len().min(len as usize);
                pool[dst.start..dst.start + n].copy_from_slice(&data[..n]);
                Some(count_result(n))
            }
        }
    }
}
