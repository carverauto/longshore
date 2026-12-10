// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! One connection's byte stream over `Io`, plain or TLS.
//!
//! With TLS the only passes over payload bytes are the cipher's own: sealing
//! reads the caller's buffer and writes the send buffer; opening reads the
//! receive buffer and writes the caller's buffer. The exception is a record
//! whose content does not fit the space left in the destination, which is
//! opened where it lies and copied out.

#[cfg(feature = "tls-core")]
use crate::post_handshake::PostHandshake;
use crate::TlsError;
use longshore_common::io::{BufId, Io, Op, Sock, Token};
#[cfg(feature = "tls-core")]
use longshore_tls::handshake::Handshake;
#[cfg(feature = "tls-core")]
use longshore_tls::record::{
    Direction, RecordError, CONTENT_ALERT, CONTENT_APPLICATION_DATA, FRAGMENT_MAX, OVERHEAD,
};

/// Outcome of feeding a completion to a stream.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Step {
    /// The stream submitted more I/O; nothing to report yet.
    Pending,
    /// The operation the owner asked for finished with this result: bytes of
    /// plaintext sent or received, 0 for end of stream, or a negated errno.
    Done(i32),
    /// TLS failed. The connection is of no further use.
    Tls(TlsError),
}

#[cfg(feature = "tls-core")]
pub(super) struct Tls {
    pub(super) handshake: Option<Handshake>,
    pub(super) tx: Direction,
    /// Content type of the records the current send produces.
    pub(super) tx_type: u8,
    /// Sealing failed part-way through a send: the keys have done all the
    /// work they may. Reported once what was sealed before it has gone out.
    pub(super) tx_error: Option<RecordError>,
    pub(super) rx: Direction,
    pub(super) tx_buf: BufId,
    pub(super) rx_buf: BufId,
    /// Size of each of the two buffers.
    pub(super) cap: u32,
    /// Most ciphertext sealed into the send buffer before sending it.
    pub(super) batch: u32,
    // Send in progress: plaintext source and how far it has been sealed.
    pub(super) src: BufId,
    pub(super) src_off: u32,
    pub(super) src_len: u32,
    pub(super) sealed: u32,
    /// Bytes in `tx_buf` to send, and how many have gone.
    pub(super) cipher_len: u32,
    pub(super) cipher_sent: u32,
    pub(super) zero_copy_min: u32,
    // Receive: unprocessed ciphertext is `rx_buf[rx_start..rx_end]`.
    pub(super) rx_start: u32,
    pub(super) rx_end: u32,
    /// Content opened in place that did not fit the destination.
    pub(super) spill_at: u32,
    pub(super) spill_len: u32,
    /// A receive into `rx_buf` behind the carried bytes is in flight
    /// ([`Stream::recv_carried`]): they must stay where they are.
    pub(super) carrying: bool,
    pub(super) dst: BufId,
    pub(super) dst_off: u32,
    pub(super) dst_max: u32,
    /// The peer sent a close alert.
    pub(super) closed: bool,
    /// Post-handshake message parser (`NewSessionTicket`, `KeyUpdate`) and counts.
    pub(super) post_hs: PostHandshake,
    /// The peer sent `KeyUpdate(update_requested)`: our next send must emit
    /// `KeyUpdate(update_not_requested)` and rotate `tx` keys first.
    pub(super) tx_key_update_pending: bool,
    /// A handshake has been started on the current connection; until then,
    /// and after `reset`, the stream is plain.
    pub(super) active: bool,
    /// Every byte the handshake wrote and read, folded: rustls's state is a
    /// function of them, and the simulator's digest cannot see into it.
    #[cfg(feature = "sim")]
    pub(super) heard: u64,
}

/// A plain or TLS byte stream over a single [`Sock`].
pub struct Stream {
    pub(super) sock: Sock,
    pub(super) send_token: Token,
    pub(super) recv_token: Token,
    #[cfg(feature = "tls-core")]
    pub(super) tls: Option<Tls>,
}

impl Stream {
    /// A plain stream. `send_token` and `recv_token` identify its operations.
    pub fn new(sock: Sock, send_token: Token, recv_token: Token) -> Stream {
        Stream {
            sock,
            send_token,
            recv_token,
            #[cfg(feature = "tls-core")]
            tls: None,
        }
    }

    /// Give the stream TLS buffers. Until `Stream::start_handshake` it stays plain.
    /// `cap` is the capacity of each buffer and must be at least
    /// [`crate::TLS_BUFFER_MIN`].
    ///
    /// `batch` bounds how much is sealed before each send. Sealing writes the
    /// send buffer, so a batch that fits in the CPU cache is cheaper than one
    /// that does not; it is clamped to at least one record and at most `cap`.
    #[cfg(feature = "tls-core")]
    pub fn with_tls_buffers(
        mut self,
        tx_buf: BufId,
        rx_buf: BufId,
        cap: u32,
        batch: u32,
        zero_copy_min: u32,
    ) -> Stream {
        assert!(
            cap >= crate::TLS_BUFFER_MIN,
            "TLS buffers must hold two records"
        );
        let batch = batch.clamp((FRAGMENT_MAX + OVERHEAD) as u32, cap);
        self.tls = Some(Tls {
            handshake: None,
            tx: Direction::new(),
            tx_type: CONTENT_APPLICATION_DATA,
            tx_error: None,
            rx: Direction::new(),
            tx_buf,
            rx_buf,
            cap,
            batch,
            src: BufId::new(0),
            src_off: 0,
            src_len: 0,
            sealed: 0,
            cipher_len: 0,
            cipher_sent: 0,
            zero_copy_min,
            rx_start: 0,
            rx_end: 0,
            spill_at: 0,
            spill_len: 0,
            carrying: false,
            dst: BufId::new(0),
            dst_off: 0,
            dst_max: 0,
            closed: false,
            post_hs: PostHandshake::new(),
            tx_key_update_pending: false,
            active: false,
            #[cfg(feature = "sim")]
            heard: 0,
        });
        self
    }

    /// True if this stream is protected (its handshake has been started).
    pub fn is_tls(&self) -> bool {
        #[cfg(feature = "tls-core")]
        {
            self.tls.as_ref().is_some_and(|t| t.active)
        }
        #[cfg(not(feature = "tls-core"))]
        {
            false
        }
    }

    /// The peer ended the stream in order, with a TLS close alert. An end
    /// of stream without one was cut short. Always false without TLS.
    pub fn peer_closed(&self) -> bool {
        #[cfg(feature = "tls-core")]
        {
            self.tls.as_ref().is_some_and(|t| t.active && t.closed)
        }
        #[cfg(not(feature = "tls-core"))]
        {
            false
        }
    }

    /// Decrypted application data is waiting that the reader did not ask for.
    /// After a complete response that means the peer sent more than it declared.
    pub fn has_unread_plaintext(&self) -> bool {
        #[cfg(feature = "tls-core")]
        {
            self.tls
                .as_ref()
                .is_some_and(|t| t.active && t.spill_len > 0)
        }
        #[cfg(not(feature = "tls-core"))]
        {
            false
        }
    }

    /// Records protected so far with the current keys, in the busier direction.
    /// Zero without TLS.
    pub fn records(&self) -> u64 {
        #[cfg(feature = "tls-core")]
        {
            self.tls
                .as_ref()
                .filter(|t| t.active)
                .map_or(0, |t| t.tx.sequence().max(t.rx.sequence()))
        }
        #[cfg(not(feature = "tls-core"))]
        {
            0
        }
    }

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

    /// Forget keys and buffered bytes; the stream is plain again until the
    /// next handshake. Call when the connection closes.
    pub fn reset(&mut self) {
        #[cfg(feature = "tls-core")]
        if let Some(t) = &mut self.tls {
            t.handshake = None;
            t.tx.clear();
            t.tx_error = None;
            t.rx.clear();
            t.post_hs.reset();
            t.tx_key_update_pending = false;
            (
                t.rx_start,
                t.rx_end,
                t.spill_len,
                t.cipher_len,
                t.cipher_sent,
                t.closed,
                t.active,
            ) = (0, 0, 0, 0, 0, false, false);
            t.carrying = false;
        }
    }

    #[expect(
        clippy::expect_used,
        reason = "a stream keeps one send and one receive in flight, which Limits::ops_max must cover"
    )]
    pub(super) fn submit<IO: Io>(io: &mut IO, token: Token, op: Op) {
        io.submit(token, op)
            .expect("Limits::ops_max must cover one send and one receive per connection");
    }

    // ---- send ------------------------------------------------------------

    /// Send `len` bytes of `buf` from `off`. On a plain stream this may
    /// complete short, exactly as `Io` does; on a TLS stream it completes
    /// only when everything has been sent.
    pub fn send<IO: Io>(
        &mut self,
        io: &mut IO,
        buf: BufId,
        off: u32,
        len: u32,
        zero_copy_min: u32,
    ) {
        let (sock, send_token) = (self.sock, self.send_token);
        #[cfg(feature = "tls-core")]
        if let Some(t) = self.tls.as_mut().filter(|t| t.active) {
            (t.src, t.src_off, t.src_len, t.sealed) = (buf, off, len, 0);
            t.tx_type = CONTENT_APPLICATION_DATA;
            t.zero_copy_min = zero_copy_min;
            t.seal_batch(io, sock, send_token);
            return;
        }
        Self::submit(
            io,
            send_token,
            Op::Send {
                sock,
                buf,
                off,
                len,
                zero_copy: len >= zero_copy_min,
            },
        );
    }

    /// Send a TLS alert: two bytes, the level and the description. Completes
    /// like [`Stream::send`]. Does nothing useful on a plain stream, which
    /// has no alerts; the two bytes of `buf` at `off` are the scratch space.
    pub fn send_alert<IO: Io>(
        &mut self,
        io: &mut IO,
        buf: BufId,
        off: u32,
        level: u8,
        description: u8,
    ) {
        let (sock, send_token) = (self.sock, self.send_token);
        io.buf(buf)[off as usize..off as usize + 2].copy_from_slice(&[level, description]);
        #[cfg(feature = "tls-core")]
        if let Some(t) = self.tls.as_mut().filter(|t| t.active) {
            (t.src, t.src_off, t.src_len, t.sealed) = (buf, off, 2, 0);
            t.tx_type = CONTENT_ALERT;
            t.zero_copy_min = u32::MAX;
            t.seal_batch(io, sock, send_token);
            return;
        }
        Self::submit(
            io,
            send_token,
            Op::Send {
                sock,
                buf,
                off,
                len: 0,
                zero_copy: false,
            },
        );
    }

    /// Send a TLS 1.3 `KeyUpdate` handshake message and immediately rotate this
    /// stream's send keys (RFC 8446 §4.6.3). When `request_update` is true,
    /// asks the peer to update its sending keys as well. Completes via
    /// [`Stream::on_send`] with `Done(0)`. No-op (`Done(0)`) on a plain stream.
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

    /// Feed a send completion to the stream.
    pub fn on_send<IO: Io>(&mut self, io: &mut IO, result: i32) -> Step {
        #[cfg(not(feature = "tls-core"))]
        {
            let _: &mut IO = io;
            Step::Done(result)
        }
        #[cfg(feature = "tls-core")]
        {
            let (sock, send_token) = (self.sock, self.send_token);
            let Some(t) = self.tls.as_mut().filter(|t| t.active) else {
                return Step::Done(result);
            };
            // A send of nothing completes with zero: that happens only when
            // sealing failed before the first record of a batch.
            if result < 0 || (result == 0 && t.cipher_len > 0) {
                return Step::Done(result);
            }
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
            // Everything sealed so far is on the wire. If sealing had to stop,
            // say so now: the connection cannot carry the rest.
            if t.tx_error.take().is_some() {
                return Step::Tls(TlsError::Record);
            }
            if t.sealed < t.src_len {
                t.seal_batch(io, sock, send_token);
                return Step::Pending;
            }
            Step::Done(longshore_common::io::count_result(t.src_len))
        }
    }

    // ---- receive ---------------------------------------------------------

    /// Receive up to `max` bytes into `buf` at `off`.
    pub fn recv<IO: Io>(&mut self, io: &mut IO, buf: BufId, off: u32, max: u32) -> Step {
        let (sock, recv_token) = (self.sock, self.recv_token);
        #[cfg(feature = "tls-core")]
        if let Some(t) = self.tls.as_mut().filter(|t| t.active) {
            (t.dst, t.dst_off, t.dst_max) = (buf, off, max);
            return t.pump_rx(io, sock, recv_token);
        }
        Self::submit(
            io,
            recv_token,
            Op::Recv {
                sock,
                buf,
                off,
                len: max,
            },
        );
        Step::Pending
    }

    /// Feed a receive completion to the stream.
    pub fn on_recv<IO: Io>(&mut self, io: &mut IO, result: i32) -> Step {
        #[cfg(not(feature = "tls-core"))]
        {
            let _: &mut IO = io;
            Step::Done(result)
        }
        #[cfg(feature = "tls-core")]
        {
            let (sock, recv_token) = (self.sock, self.recv_token);
            let Some(t) = self.tls.as_mut().filter(|t| t.active) else {
                return Step::Done(result);
            };
            if result <= 0 {
                return Step::Done(result);
            }
            t.rx_end += result.unsigned_abs();
            t.pump_rx(io, sock, recv_token)
        }
    }
}
