// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Sealing outgoing bytes into records and opening received records into the destination.

use crate::stream::{Step, Stream, Tls};
use crate::TlsError;
use longshore_common::io::{count_result, Io, Op, Sock, Token};
use longshore_tls::record::{
    record_len, RecordError, CONTENT_ALERT, CONTENT_APPLICATION_DATA, CONTENT_HANDSHAKE,
    FRAGMENT_MAX, HANDSHAKE_KEY_UPDATE, HEADER_LEN, KEY_UPDATE_NOT_REQUESTED, KEY_UPDATE_REQUESTED,
    OVERHEAD,
};

struct OpenedRecord {
    ctype: u8,
    len: usize,
    direct: bool,
    record_at: u32,
}

impl Tls {
    /// Seal a 5-byte TLS 1.3 `KeyUpdate` message under the current `tx` keys
    /// into `dst` and immediately rotate `tx` to the next key generation.
    pub(super) fn seal_key_update(
        &mut self,
        dst: &mut [u8],
        request_update: bool,
    ) -> Result<usize, RecordError> {
        if !self.tx.can_update_keys() {
            return Err(RecordError::BadKey);
        }
        let flag = if request_update {
            KEY_UPDATE_REQUESTED
        } else {
            KEY_UPDATE_NOT_REQUESTED
        };
        let msg = [HANDSHAKE_KEY_UPDATE, 0, 0, 1, flag];
        let n = self.tx.seal(CONTENT_HANDSHAKE, &msg, dst)?;
        self.tx.update_keys()?;
        self.tx_key_update_pending = false;
        Ok(n)
    }

    /// Seal as many records as fit in the send buffer and submit them.
    pub(super) fn seal_batch<IO: Io>(&mut self, io: &mut IO, sock: Sock, token: Token) {
        let (src, dst) = io.buf_pair(self.src, self.tx_buf);
        let dst = &mut dst[..self.batch as usize];
        let mut out = 0usize;
        if self.tx_key_update_pending {
            match self.seal_key_update(&mut dst[out..], false) {
                Ok(len) => out += len,
                Err(e) => {
                    self.tx_error = Some(e);
                    (self.cipher_len, self.cipher_sent) = (0, 0);
                    Stream::submit(
                        io,
                        token,
                        Op::Send {
                            sock,
                            buf: self.tx_buf,
                            off: 0,
                            len: 0,
                            zero_copy: false,
                        },
                    );
                    return;
                }
            }
        }
        while self.sealed < self.src_len {
            let n = ((self.src_len - self.sealed) as usize).min(FRAGMENT_MAX);
            if out + n + OVERHEAD > dst.len() {
                break;
            }
            let from = (self.src_off + self.sealed) as usize;
            // Reads the caller's bytes, writes the record: the only pass over them.
            match self
                .tx
                .seal(self.tx_type, &src[from..from + n], &mut dst[out..])
            {
                Ok(len) => out += len,
                // The keys have reached their record limit (or are gone).
                // Send what is sealed; `on_send` reports the failure after it.
                Err(e) => {
                    self.tx_error = Some(e);
                    break;
                }
            }
            self.sealed += n as u32;
        }
        (self.cipher_len, self.cipher_sent) = (out as u32, 0);
        Stream::submit(
            io,
            token,
            Op::Send {
                sock,
                buf: self.tx_buf,
                off: 0,
                len: out as u32,
                zero_copy: out as u32 >= self.zero_copy_min,
            },
        );
    }

    /// Make space at the end of the receive buffer for more ciphertext.
    pub(super) fn make_room<IO: Io>(&mut self, io: &mut IO) -> Result<(), TlsError> {
        if self.rx_start == self.rx_end {
            (self.rx_start, self.rx_end) = (0, 0);
        } else if self.rx_end == self.cap {
            if self.rx_start == 0 {
                // A single record larger than the buffer.
                return Err(TlsError::BadRecord);
            }
            io.buf(self.rx_buf)
                .copy_within(self.rx_start as usize..self.rx_end as usize, 0);
            (self.rx_start, self.rx_end) = (0, self.rx_end - self.rx_start);
        }
        Ok(())
    }

    /// Open the next complete record from `rx_buf` into `dst` (or in place).
    /// Returns `Ok(None)` when no complete record is buffered yet.
    fn open_next<IO: Io>(
        &mut self,
        io: &mut IO,
        at: usize,
        space: usize,
    ) -> Result<Option<OpenedRecord>, TlsError> {
        let (rx, dst) = io.buf_pair(self.rx_buf, self.dst);
        let avail = &mut rx[self.rx_start as usize..self.rx_end as usize];
        let len = match record_len(avail) {
            Err(_) => return Err(TlsError::BadRecord),
            Ok(Some(len)) if avail.len() >= len => len,
            Ok(_) => return Ok(None),
        };
        let needed = self.rx.open_room(len);
        // The last record of a body usually fits except for its type byte.
        // One byte over means the content itself cannot overrun.
        let borrow = needed == space + 1 && at + needed <= dst.len();
        let direct = needed <= space || borrow;
        let lent = borrow.then(|| dst[at + space]);
        let opened = if direct {
            self.rx.open(&avail[..len], &mut dst[at..at + needed])
        } else {
            self.rx.open_in_place(&mut avail[..len])
        };
        if let Some(byte) = lent {
            dst[at + space] = byte;
        }
        let (ctype, n) = match opened {
            Ok(v) => v,
            // A deliberate bug the explorations must find: a record that
            // fails authentication handed out as if it had not.
            Err(_) if cfg!(longshore_mutant = "tls_flip_delivered") => {
                (CONTENT_APPLICATION_DATA, len - OVERHEAD)
            }
            Err(_) => return Err(TlsError::Record),
        };
        let record_at = self.rx_start;
        self.rx_start += len as u32;
        Ok(Some(OpenedRecord {
            ctype,
            len: n,
            direct,
            record_at,
        }))
    }

    /// Deliver plaintext to the destination, or ask `Io` for more ciphertext.
    pub(super) fn pump_rx<IO: Io>(&mut self, io: &mut IO, sock: Sock, token: Token) -> Step {
        let mut produced = 0u32;
        // Content left over from a record that did not fit last time.
        if self.spill_len > 0 {
            return Step::Done(count_result(self.deliver_spill(io)));
        }
        while produced < self.dst_max && !self.closed {
            let space = (self.dst_max - produced) as usize;
            let at = (self.dst_off + produced) as usize;
            let Some(OpenedRecord {
                ctype,
                len: n,
                direct,
                record_at,
            }) = (match self.open_next(io, at, space) {
                Ok(v) => v,
                Err(e) => return Step::Tls(e),
            })
            else {
                break;
            };
            match ctype {
                // RFC 8446 §5.1: nothing may come between the fragments of a
                // handshake message, not even an alert.
                CONTENT_APPLICATION_DATA | CONTENT_ALERT if self.post_hs.in_progress() => {
                    return Step::Tls(TlsError::BadRecord);
                }
                CONTENT_APPLICATION_DATA if direct => produced += n as u32,
                CONTENT_APPLICATION_DATA => {
                    produced += self.copy_and_spill(io, record_at, at, n, space);
                    if self.spill_len > 0 {
                        break;
                    }
                }
                CONTENT_HANDSHAKE => {
                    let (rx, dst) = io.buf_pair(self.rx_buf, self.dst);
                    let plain = if direct {
                        &dst[at..at + n]
                    } else {
                        let start = record_at as usize + HEADER_LEN;
                        &rx[start..start + n]
                    };
                    if let Err(e) =
                        self.post_hs
                            .feed(plain, &mut self.rx, &mut self.tx_key_update_pending)
                    {
                        return Step::Tls(e);
                    }
                }
                // close_notify is an orderly end of stream; any other alert is a failure.
                CONTENT_ALERT if n == 2 => {
                    let (rx, dst) = io.buf_pair(self.rx_buf, self.dst);
                    let description = if direct {
                        dst[at + 1]
                    } else {
                        rx[record_at as usize + HEADER_LEN + 1]
                    };
                    if description == 0 {
                        self.closed = true;
                    } else {
                        return Step::Tls(TlsError::Alert(description));
                    }
                }
                _ => return Step::Tls(TlsError::BadRecord),
            }
        }
        if produced > 0 {
            return Step::Done(count_result(produced));
        }
        if self.closed || self.dst_max == 0 {
            return Step::Done(0);
        }
        self.recv_more(io, sock, token)
    }

    /// Copy content left over from an earlier record into the destination;
    /// returns the bytes delivered.
    #[inline]
    fn deliver_spill<IO: Io>(&mut self, io: &mut IO) -> u32 {
        let n = self.spill_len.min(self.dst_max);
        let (rx, dst) = io.buf_pair(self.rx_buf, self.dst);
        dst[self.dst_off as usize..(self.dst_off + n) as usize]
            .copy_from_slice(&rx[self.spill_at as usize..(self.spill_at + n) as usize]);
        self.spill_at += n;
        self.spill_len -= n;
        n
    }

    /// Copy what fits of a record opened in place; keep the rest for the next
    /// call. Returns the bytes delivered.
    #[inline]
    fn copy_and_spill<IO: Io>(
        &mut self,
        io: &mut IO,
        record_at: u32,
        at: usize,
        n: usize,
        space: usize,
    ) -> u32 {
        let take = n.min(space);
        let from = record_at as usize + HEADER_LEN;
        let (rx_bytes, dst_bytes) = io.buf_pair(self.rx_buf, self.dst);
        dst_bytes[at..at + take].copy_from_slice(&rx_bytes[from..from + take]);
        self.spill_at = (from + take) as u32;
        self.spill_len = (n - take) as u32;
        take as u32
    }

    /// Make room and ask `Io` for more ciphertext.
    #[inline]
    fn recv_more<IO: Io>(&mut self, io: &mut IO, sock: Sock, token: Token) -> Step {
        if let Err(e) = self.make_room(io) {
            return Step::Tls(e);
        }
        Stream::submit(
            io,
            token,
            Op::Recv {
                sock,
                buf: self.rx_buf,
                off: self.rx_end,
                len: self.cap - self.rx_end,
            },
        );
        Step::Pending
    }
}
