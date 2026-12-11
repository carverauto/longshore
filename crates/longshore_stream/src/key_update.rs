// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! TLS 1.3 `KeyUpdate` on a stream: sending one, and what has been received
//! and sent so far. Received `KeyUpdate` messages are parsed in
//! `post_handshake`.

use crate::stream::{Step, Stream};
#[cfg(feature = "tls-core")]
use crate::TlsError;
use longshore_common::io::Io;
#[cfg(feature = "tls-core")]
use longshore_common::io::{Op, EBUSY};

impl Stream {
    /// Post-handshake `NewSessionTicket` messages received on this connection.
    /// Zero without TLS or under `--cfg longshore_explore`.
    pub fn new_session_tickets(&self) -> u64 {
        #[cfg(feature = "tls-core")]
        {
            self.tls
                .as_ref()
                .filter(|t| t.active)
                .map_or(0, |t| t.post_hs.new_session_tickets.get())
        }
        #[cfg(not(feature = "tls-core"))]
        {
            0
        }
    }

    /// Post-handshake `KeyUpdate` messages received and applied on this connection.
    /// Zero without TLS.
    pub fn rx_key_updates(&self) -> u64 {
        #[cfg(feature = "tls-core")]
        {
            self.tls
                .as_ref()
                .filter(|t| t.active)
                .map_or(0, |t| t.rx.key_updates())
        }
        #[cfg(not(feature = "tls-core"))]
        {
            0
        }
    }

    /// `KeyUpdate` messages sent and applied on this connection.
    /// Zero without TLS.
    pub fn tx_key_updates(&self) -> u64 {
        #[cfg(feature = "tls-core")]
        {
            self.tls
                .as_ref()
                .filter(|t| t.active)
                .map_or(0, |t| t.tx.key_updates())
        }
        #[cfg(not(feature = "tls-core"))]
        {
            0
        }
    }

    /// True if the peer sent `KeyUpdate(update_requested)` and our reciprocal
    /// `KeyUpdate(update_not_requested)` has not yet been sealed.
    pub fn key_update_pending(&self) -> bool {
        #[cfg(feature = "tls-core")]
        {
            self.tls
                .as_ref()
                .is_some_and(|t| t.active && t.tx_key_update_pending)
        }
        #[cfg(not(feature = "tls-core"))]
        {
            false
        }
    }

    /// Send a TLS 1.3 `KeyUpdate` handshake message and immediately rotate this
    /// stream's send keys (RFC 8446 §4.6.3). When `request_update` is true,
    /// asks the peer to update its sending keys as well. Completes via
    /// [`Stream::on_send`] with `Done(0)`. No-op (`Done(0)`) on a plain stream.
    ///
    /// Like every send, one at a time: while a [`Stream::send`] or
    /// [`Stream::send_alert`] has not completed, the send buffer and the send
    /// token are its own. Called then, this sends nothing, changes nothing,
    /// and returns `Done(-EBUSY)`; call it again once that send completes.
    pub fn send_key_update<IO: Io>(&mut self, io: &mut IO, request_update: bool) -> Step {
        #[cfg(not(feature = "tls-core"))]
        {
            let _: (&mut IO, bool) = (io, request_update);
            Step::Done(0)
        }
        #[cfg(feature = "tls-core")]
        {
            let (sock, send_token) = (self.sock, self.send_token);
            let Some(t) = self.tls.as_mut().filter(|t| t.active) else {
                return Step::Done(0);
            };
            // Ciphertext still to go out, plaintext still to seal, or a send
            // of nothing in flight to report a sealing failure.
            if t.cipher_sent < t.cipher_len || t.sealed < t.src_len || t.tx_error.is_some() {
                return Step::Done(-EBUSY);
            }
            let cap = t.batch as usize;
            let n = match t.seal_key_update(&mut io.buf(t.tx_buf)[..cap], request_update) {
                Ok(n) => n,
                Err(_) => return Step::Tls(TlsError::Record),
            };
            (t.src_len, t.sealed) = (0, 0);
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
            Step::Pending
        }
    }
}
