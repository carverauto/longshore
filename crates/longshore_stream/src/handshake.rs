// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Driving the TLS handshake over the stream until traffic keys are installed.

use crate::stream::{Step, Stream};
use crate::TlsError;
use longshore_common::io::{Io, Op, ECONNRESET};
use longshore_tls::handshake::Handshake;

impl Stream {
    // ---- handshake -------------------------------------------------------

    /// Begin a TLS handshake on a connected socket. Drive it by passing
    /// send and receive completions to [`Stream::on_handshake`].
    ///
    /// Returns [`Step::Tls`] with [`TlsError::Setup`] if the stream has no
    /// TLS buffers or either staging buffer is smaller than the configured
    /// capacity.
    pub fn start_handshake<IO: Io>(&mut self, io: &mut IO, handshake: Handshake) -> Step {
        // A stream built without TLS buffers cannot carry a handshake.
        let Some(t) = self.tls.as_mut() else {
            return Step::Tls(TlsError::Setup);
        };
        if io.buf(t.tx_buf).len() < t.cap as usize || io.buf(t.rx_buf).len() < t.cap as usize {
            return Step::Tls(TlsError::Setup);
        }
        t.handshake = Some(handshake);
        t.active = true;
        #[cfg(feature = "seeded-tls")]
        {
            t.heard = 0;
        }
        t.post_hs.reset();
        t.tx_key_update_pending = false;
        (t.rx_start, t.rx_end, t.spill_len, t.closed) = (0, 0, 0, false);
        self.pump_handshake(io)
    }

    pub(super) fn pump_handshake<IO: Io>(&mut self, io: &mut IO) -> Step {
        let (sock, send_token, recv_token) = (self.sock, self.send_token, self.recv_token);
        let Some(t) = self.tls.as_mut() else {
            return Step::Tls(TlsError::Setup);
        };
        loop {
            // Driven after the handshake ended: not a handshake any more.
            let Some(hs) = t.handshake.as_mut() else {
                return Step::Tls(TlsError::Handshake);
            };
            let n = hs.write(&mut io.buf(t.tx_buf)[..t.cap as usize]);
            #[cfg(feature = "seeded-tls")]
            crate::digest::fold(&mut t.heard, 1, &io.buf(t.tx_buf)[..n]);
            if n > 0 {
                (t.cipher_len, t.cipher_sent) = (n as u32, 0);
                Self::submit(
                    io,
                    send_token,
                    Op::Send {
                        sock,
                        buf: t.tx_buf,
                        off: 0,
                        len: n as u32,
                        zero_copy: false,
                    },
                );
                return Step::Pending;
            }
            if hs.is_done() {
                #[expect(clippy::expect_used, reason = "hs, just found done, is this handshake")]
                let done = t.handshake.take().expect("checked above");
                return match done.finish(&mut t.tx, &mut t.rx) {
                    Ok(()) => Step::Done(0),
                    Err(e) => Step::Tls(e.into()),
                };
            }
            let used = match hs.read(&io.buf(t.rx_buf)[t.rx_start as usize..t.rx_end as usize]) {
                Ok(consumed) => consumed as u32,
                Err(e) => return Step::Tls(e.into()),
            };
            #[cfg(feature = "seeded-tls")]
            crate::digest::fold(
                &mut t.heard,
                2,
                &io.buf(t.rx_buf)[t.rx_start as usize..(t.rx_start + used) as usize],
            );
            t.rx_start += used;
            if used > 0 {
                continue;
            }
            // Nothing to send and no whole record to read: wait for bytes.
            if let Err(e) = t.make_room(io) {
                return Step::Tls(e);
            }
            Self::submit(
                io,
                recv_token,
                Op::Recv {
                    sock,
                    buf: t.rx_buf,
                    off: t.rx_end,
                    len: t.cap - t.rx_end,
                },
            );
            return Step::Pending;
        }
    }

    /// Feed a send (`sent = true`) or receive completion during the
    /// handshake. `Done(0)` means the handshake completed; a negative
    /// `Done` or `Done(0)` on a receive of zero bytes is reported as given.
    pub fn on_handshake<IO: Io>(&mut self, io: &mut IO, sent: bool, result: i32) -> Step {
        let (sock, send_token) = (self.sock, self.send_token);
        let Some(t) = self.tls.as_mut() else {
            return Step::Tls(TlsError::Setup);
        };
        if result <= 0 {
            // A negative errno, or the peer closed mid-handshake.
            return Step::Done(if result == 0 { -ECONNRESET } else { result });
        }
        if sent {
            t.cipher_sent += result.unsigned_abs();
            if t.cipher_sent < t.cipher_len {
                Self::submit(
                    io,
                    send_token,
                    Op::Send {
                        sock,
                        buf: t.tx_buf,
                        off: t.cipher_sent,
                        len: t.cipher_len - t.cipher_sent,
                        zero_copy: false,
                    },
                );
                return Step::Pending;
            }
        } else {
            t.rx_end += result.unsigned_abs();
        }
        self.pump_handshake(io)
    }
}
