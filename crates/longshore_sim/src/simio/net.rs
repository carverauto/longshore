// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Thin adapter from Longshore's socket operations to `ultrastate_sim::Sockets`.

use super::{NetFaults, Virtual};
use longshore_common::io::posix::errno::linux::{EINVAL, EIO};
use longshore_common::io::{
    count_result, BufId, Limits, Sock, EADDRINUSE, EAGAIN, EBADF, ECONNREFUSED, ECONNRESET,
    ENAMETOOLONG, ENFILE, ENOENT, ENOSPC, ENOTCONN, EPIPE,
};
use std::net::SocketAddr;
use ultrastate_sim::{NetError, Shut};

pub(super) const fn net_faults(f: super::Faults) -> NetFaults {
    NetFaults::NONE
        .with_connect_refused(f.connect_refused)
        .with_reset(f.reset)
        .with_short_send(f.short_send)
        .with_partial_recv(f.partial_recv)
        .with_bit_flip(f.bit_flip)
        .with_udp_drop(f.udp_drop)
}

pub(super) const fn net_errno(e: NetError) -> i32 {
    -match e {
        NetError::BadSocket => EBADF,
        NetError::Invalid => EINVAL,
        NetError::WouldBlock => EAGAIN,
        NetError::ConnectionRefused => ECONNREFUSED,
        NetError::ConnectionReset => ECONNRESET,
        NetError::BrokenPipe => EPIPE,
        NetError::NotConnected => ENOTCONN,
        NetError::AddrInUse => EADDRINUSE,
        NetError::NameTooLong => ENAMETOOLONG,
        NetError::NotFound => ENOENT,
        NetError::NoFileSlots => ENFILE,
        NetError::NoSpace => ENOSPC,
        NetError::Io => EIO,
    }
}

impl Virtual {
    pub(super) fn is_udp(&self, sock: Sock) -> bool {
        self.sockets.is_udp(sock.get())
    }

    pub(super) fn is_unix(&self, sock: Sock) -> bool {
        self.sockets.is_unix(sock.get())
    }

    pub(super) fn sim_connect(&mut self, sock: Sock, addr: SocketAddr) -> Option<i32> {
        match self.sockets.connect(sock.get(), addr, 0, &mut self.rng) {
            Ok(out) => {
                self.armed_accepted[sock.get() as usize] = false;
                Some(longshore_common::io::Segment::new(out.segment(), out.path_limit()).encode())
            }
            Err(NetError::WouldBlock) => None,
            Err(e) => Some(net_errno(e)),
        }
    }

    pub(super) fn sim_connect_unix(&mut self, sock: Sock, path_with_nul: &[u8]) -> Option<i32> {
        match self
            .sockets
            .connect_unix(sock.get(), path_with_nul, 0, &mut self.rng)
        {
            Ok(()) => {
                self.armed_accepted[sock.get() as usize] = false;
                Some(0)
            }
            Err(NetError::WouldBlock) => None,
            Err(e) => Some(net_errno(e)),
        }
    }

    pub(super) fn sim_connect_udp(&mut self, sock: Sock, addr: SocketAddr) -> Option<i32> {
        self.armed_accepted[sock.get() as usize] = false;
        Some(
            self.sockets
                .connect_udp(sock.get(), addr)
                .map_or_else(net_errno, |()| 0),
        )
    }

    pub(super) fn sim_accept(&mut self, listener: Sock, sock: Sock) -> Option<i32> {
        match self.sockets.accept(listener.get(), sock.get()) {
            Ok(()) => {
                self.armed_accepted[sock.get() as usize] = false;
                Some(0)
            }
            Err(NetError::WouldBlock) => None,
            Err(e) => Some(net_errno(e)),
        }
    }

    pub(super) fn sim_udp_send(
        &mut self,
        sock: Sock,
        pool: &[u8],
        limits: &Limits,
        (buf, off, len): (BufId, u32, u32),
    ) -> Option<i32> {
        let src = &pool[limits.range(buf, off, len)];
        Some(
            self.sockets
                .udp_send(sock.get(), src, 0, &mut self.rng)
                .map_or_else(net_errno, count_result),
        )
    }

    pub(super) fn sim_udp_recv(
        &mut self,
        sock: Sock,
        pool: &mut [u8],
        limits: &Limits,
        (buf, off, len): (BufId, u32, u32),
        no_wait: bool,
    ) -> Option<i32> {
        let dst = &mut pool[limits.range(buf, off, len)];
        match self.sockets.udp_recv(sock.get(), dst, 0) {
            Ok(n) => Some(count_result(n)),
            Err(NetError::WouldBlock) => no_wait.then_some(-EAGAIN),
            Err(e) => Some(net_errno(e)),
        }
    }

    pub(super) fn sim_send(
        &mut self,
        sock: Sock,
        pool: &[u8],
        limits: &Limits,
        (buf, off, len): (BufId, u32, u32),
    ) -> Option<i32> {
        let src = &pool[limits.range(buf, off, len)];
        match self.sockets.send(sock.get(), src, 0, &mut self.rng) {
            Ok(out) => {
                if let Some(peer) = out.woken_peer() {
                    self.area.wake(peer);
                }
                Some(count_result(out.bytes()))
            }
            Err(NetError::WouldBlock) => None,
            Err(e) => Some(net_errno(e)),
        }
    }

    pub(super) fn sim_recv(
        &mut self,
        sock: Sock,
        pool: &mut [u8],
        limits: &Limits,
        (buf, off, len): (BufId, u32, u32),
        no_wait: bool,
    ) -> Option<i32> {
        let dst = &mut pool[limits.range(buf, off, len)];
        match self.sockets.recv(sock.get(), dst, 0, &mut self.rng) {
            Ok(n) => Some(count_result(n)),
            Err(NetError::WouldBlock) => no_wait.then_some(-EAGAIN),
            Err(e) => Some(net_errno(e)),
        }
    }

    pub(super) fn sim_shutdown(
        &mut self,
        sock: Sock,
        how: longshore_common::io::Shut,
    ) -> Option<i32> {
        if self.sockets.is_udp(sock.get()) {
            return Some(-ENOTCONN);
        }
        let s = match how {
            longshore_common::io::Shut::Read => Shut::Read,
            longshore_common::io::Shut::Write => Shut::Write,
            longshore_common::io::Shut::Both => Shut::Both,
        };
        Some(
            self.sockets
                .shutdown(sock.get(), s)
                .map_or_else(net_errno, |()| 0),
        )
    }

    pub(super) fn sim_close(&mut self, sock: Sock) -> Option<i32> {
        self.area.leave(sock.get(), true);
        self.armed_accepted[sock.get() as usize] = false;
        Some(
            self.sockets
                .close(sock.get())
                .map_or_else(net_errno, |()| 0),
        )
    }
}
