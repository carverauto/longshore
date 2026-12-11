// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of a stream goes into a model checker's digest of the simulator
//! (`longshore_common::sim::digest`). The bytes in its buffers are the
//! simulator's, and go in with them.
//!
//! A plain stream is its socket and tokens. A TLS stream adds where each
//! direction stands. rustls cannot be looked into while it handshakes, but
//! with seeded randomness its state is a function of the bytes it wrote
//! and read, which the stream folds as they pass (`heard`); after the
//! handshake the keys are a function of the same bytes, so each direction
//! goes in by its provider, sequence number and key-update count, and the
//! fold stays.

use crate::stream::Stream;
#[cfg(feature = "tls-core")]
use crate::stream::Tls;
use longshore_common::sim::digest::{Digest, Digester};

/// Fold `bytes`, written (`side` 1) or read (`side` 2) by the handshake,
/// into `heard`: FNV-1a over the side, the length and the bytes.
#[cfg(feature = "tls-core")]
pub(crate) fn fold(heard: &mut u64, side: u8, bytes: &[u8]) {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    if bytes.is_empty() {
        return;
    }
    let mut h = if *heard == 0 {
        0xcbf2_9ce4_8422_2325
    } else {
        *heard
    };
    for b in [side]
        .iter()
        .chain(&(bytes.len() as u32).to_le_bytes())
        .chain(bytes)
    {
        h = (h ^ u64::from(*b)).wrapping_mul(PRIME);
    }
    *heard = h;
}

impl Digest for Stream {
    fn digest(&self, d: &mut Digester) {
        let Stream {
            sock,
            send_token,
            recv_token,
            #[cfg(feature = "tls-core")]
            tls,
        } = self;
        d.add(&sock);
        d.add(&send_token);
        d.add(&recv_token);
        #[cfg(feature = "tls-core")]
        tls.digest(d);
    }
}

#[cfg(feature = "tls-core")]
impl Digest for Tls {
    fn digest(&self, d: &mut Digester) {
        let Tls {
            handshake,
            tx,
            tx_type,
            tx_error,
            rx,
            tx_buf,
            rx_buf,
            cap,
            batch,
            src,
            src_off,
            src_len,
            sealed,
            cipher_len,
            cipher_sent,
            zero_copy_min,
            rx_start,
            rx_end,
            spill_at,
            spill_len,
            carrying,
            dst,
            dst_off,
            dst_max,
            closed,
            post_hs,
            tx_key_update_pending,
            active,
            heard,
        } = self;
        // Whether the handshake runs; what it has done is in `heard`.
        d.add(&handshake.is_some());
        d.add(&(
            tx.provider(),
            tx.sequence(),
            tx.key_updates(),
            rx.provider(),
            rx.sequence(),
            rx.key_updates(),
        ));
        // Only whether sealing stopped is read back.
        d.add(&(tx_type, tx_error.is_some(), tx_buf, rx_buf, cap, batch));
        d.add(&(src, src_off, src_len, sealed, cipher_len, cipher_sent));
        d.add(&(
            zero_copy_min,
            rx_start,
            rx_end,
            spill_at,
            spill_len,
            carrying,
        ));
        d.add(&(
            post_hs.hdr,
            post_hs.hdr_len,
            post_hs.msg_type,
            post_hs.rem,
            tx_key_update_pending,
        ));
        d.add(&(dst, dst_off, dst_max, closed, active, heard));
    }
}

#[cfg(feature = "tls-core")]
impl Stream {
    /// The bytes of its TLS buffers it will read again, as (buffer, from,
    /// to): the ciphertext still to send, the ciphertext received and not
    /// yet opened, the content opened and not yet handed out. Everything
    /// else in them is written before it is read; a digest that leaves the
    /// buffers out takes these instead. Empty for a plain stream.
    pub fn live(&self) -> [(longshore_common::io::BufId, u32, u32); 3] {
        let none = (longshore_common::io::BufId::new(0), 0, 0);
        match self.tls.as_ref() {
            Some(t) => [
                (t.tx_buf, t.cipher_sent, t.cipher_len),
                (t.rx_buf, t.rx_start, t.rx_end),
                (t.rx_buf, t.spill_at, t.spill_at + t.spill_len),
            ],
            None => [none; 3],
        }
    }
}
