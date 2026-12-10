// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Checking a connection that has been idle, before it carries another request.

use crate::stream::Stream;
#[cfg(feature = "tls-core")]
use crate::stream::Tls;
use longshore_common::io::{BufId, Io, Op, EAGAIN};
#[cfg(feature = "tls-core")]
use longshore_common::io::{Sock, Token};
#[cfg(feature = "tls-core")]
use longshore_tls::record::{record_len, CONTENT_APPLICATION_DATA, CONTENT_HANDSHAKE, HEADER_LEN};

/// What a connection that should be silent turned out to hold.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum IdleCheck {
    /// A read that does not wait was submitted; pass its completion to
    /// [`Stream::on_idle_check`].
    Pending,
    /// Nothing unexpected has arrived. The connection can be used again.
    Clean,
    /// The peer has closed the connection, or it has failed, or what has
    /// arrived cannot be told apart from that.
    Closed,
    /// The peer sent bytes nobody asked for: more than the last response
    /// declared. Nothing on this connection can be trusted to be in step.
    Dirty,
}

impl Stream {
    /// Look at an idle connection without waiting. On a plain connection one
    /// byte of `scratch` at `off` is used as the place to read into.
    pub fn check_idle<IO: Io>(&mut self, io: &mut IO, scratch: BufId, off: u32) -> IdleCheck {
        let (sock, token) = (self.sock, self.recv_token);
        #[cfg(feature = "tls-core")]
        if let Some(t) = self.tls.as_mut().filter(|t| t.active) {
            return t.idle_step(io, sock, token);
        }
        Self::submit(
            io,
            token,
            Op::RecvNow {
                sock,
                buf: scratch,
                off,
                len: 1,
            },
        );
        IdleCheck::Pending
    }

    /// The read submitted by [`Stream::check_idle`] completed with `result`.
    pub fn on_idle_check<IO: Io>(&mut self, io: &mut IO, result: i32) -> IdleCheck {
        #[cfg(not(feature = "tls-core"))]
        {
            let _: &mut IO = io;
            match result {
                r if r == -EAGAIN => IdleCheck::Clean,
                r if r > 0 => IdleCheck::Dirty,
                _ => IdleCheck::Closed,
            }
        }
        #[cfg(feature = "tls-core")]
        {
            let (sock, token) = (self.sock, self.recv_token);
            let Some(t) = self.tls.as_mut().filter(|t| t.active) else {
                return match result {
                    r if r == -EAGAIN => IdleCheck::Clean,
                    r if r > 0 => IdleCheck::Dirty,
                    _ => IdleCheck::Closed,
                };
            };
            if result == -EAGAIN {
                // Nothing more has arrived. Part of a record left waiting is not
                // silence: what it will turn out to be is unknown.
                return if t.rx_start == t.rx_end {
                    IdleCheck::Clean
                } else {
                    IdleCheck::Closed
                };
            }
            if result <= 0 {
                return IdleCheck::Closed;
            }
            t.rx_end += result.unsigned_abs();
            t.idle_step(io, sock, token)
        }
    }
}

#[cfg(feature = "tls-core")]
impl Tls {
    /// Open every complete record already received, then read again without
    /// waiting. Post-handshake `NewSessionTicket` and `KeyUpdate` messages
    /// are expected at any time and applied (rotating `rx` keys and marking
    /// a reciprocal `tx` update pending if requested). Application data is
    /// not, and an alert or invalid handshake framing ends the connection.
    fn idle_step<IO: Io>(&mut self, io: &mut IO, sock: Sock, token: Token) -> IdleCheck {
        if self.spill_len > 0 {
            return IdleCheck::Dirty;
        }
        if self.closed {
            return IdleCheck::Closed;
        }
        loop {
            let avail = &mut io.buf(self.rx_buf)[self.rx_start as usize..self.rx_end as usize];
            let len = match record_len(avail) {
                Err(_) => return IdleCheck::Closed,
                Ok(Some(len)) if avail.len() >= len => len,
                Ok(_) => break,
            };
            match self.rx.open_in_place(&mut avail[..len]) {
                Ok((CONTENT_HANDSHAKE, n)) => {
                    if self
                        .post_hs
                        .feed(
                            &avail[HEADER_LEN..HEADER_LEN + n],
                            &mut self.rx,
                            &mut self.tx_key_update_pending,
                        )
                        .is_err()
                    {
                        return IdleCheck::Closed;
                    }
                }
                Ok((CONTENT_APPLICATION_DATA, _)) if self.post_hs.in_progress() => {
                    return IdleCheck::Closed;
                }
                // A record of padding alone carries nothing.
                Ok((CONTENT_APPLICATION_DATA, 0)) => {}
                Ok((CONTENT_APPLICATION_DATA, _)) => return IdleCheck::Dirty,
                // An alert, a failed record, or a type that should not exist.
                _ => return IdleCheck::Closed,
            }
            self.rx_start += len as u32;
        }
        if self.make_room(io).is_err() {
            return IdleCheck::Closed;
        }
        Stream::submit(
            io,
            token,
            Op::RecvNow {
                sock,
                buf: self.rx_buf,
                off: self.rx_end,
                len: self.cap - self.rx_end,
            },
        );
        IdleCheck::Pending
    }
}
