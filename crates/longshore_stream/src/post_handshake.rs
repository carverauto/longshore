// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Post-handshake TLS 1.3 handshake messages (`NewSessionTicket` and `KeyUpdate`).
//!
//! RFC 8446 §4.6 allows a peer to send `NewSessionTicket` (4) and `KeyUpdate`
//! (24) in `CONTENT_HANDSHAKE` records at any time after the handshake.
//! Handshake messages may be coalesced or fragmented across records, except
//! that a `KeyUpdate` must end on a record boundary (§5.1) and no application
//! data may be interleaved inside a fragmented handshake message.

use crate::TlsError;
use longshore_common::diag::Count;
use longshore_tls::record::{
    Direction, HANDSHAKE_KEY_UPDATE, HANDSHAKE_NEW_SESSION_TICKET, KEY_UPDATE_NOT_REQUESTED,
    KEY_UPDATE_REQUESTED,
};

/// Parser state and diagnostic counts for post-handshake `CONTENT_HANDSHAKE` records.
pub(super) struct PostHandshake {
    pub(super) hdr: [u8; 4],
    pub(super) hdr_len: u8,
    pub(super) msg_type: u8,
    pub(super) rem: u32,
    pub(super) new_session_tickets: Count,
}

impl PostHandshake {
    pub(super) const fn new() -> PostHandshake {
        PostHandshake {
            hdr: [0; 4],
            hdr_len: 0,
            msg_type: 0,
            rem: 0,
            new_session_tickets: Count::ZERO,
        }
    }

    pub(super) fn reset(&mut self) {
        self.hdr = [0; 4];
        self.hdr_len = 0;
        self.msg_type = 0;
        self.rem = 0;
        self.new_session_tickets = Count::ZERO;
    }

    /// True if a post-handshake message is partway through across records.
    #[inline]
    pub(super) const fn in_progress(&self) -> bool {
        self.hdr_len > 0 || self.rem > 0
    }

    /// Parse one decrypted `CONTENT_HANDSHAKE` record. On `KeyUpdate`, rotates
    /// `rx` keys immediately and sets `tx_update_pending` when the peer asked
    /// for a reciprocal update (`update_requested`).
    pub(super) fn feed(
        &mut self,
        bytes: &[u8],
        rx: &mut Direction,
        tx_update_pending: &mut bool,
    ) -> Result<(), TlsError> {
        // RFC 8446 §5.1 forbids zero-length Handshake fragments.
        if bytes.is_empty() {
            return Err(TlsError::BadRecord);
        }
        let mut pos = 0usize;
        while pos < bytes.len() {
            if self.rem == 0 {
                let need = 4 - self.hdr_len as usize;
                let take = (bytes.len() - pos).min(need);
                self.hdr[self.hdr_len as usize..self.hdr_len as usize + take]
                    .copy_from_slice(&bytes[pos..pos + take]);
                self.hdr_len += take as u8;
                pos += take;
                if self.hdr_len < 4 {
                    break;
                }
                let msg_type = self.hdr[0];
                let msg_len = u32::from_be_bytes([0, self.hdr[1], self.hdr[2], self.hdr[3]]);
                // A finished header is no part of the state: clear it so
                // states that differ only in a header already parsed are one.
                self.hdr = [0; 4];
                self.hdr_len = 0;
                match msg_type {
                    HANDSHAKE_NEW_SESSION_TICKET => {
                        self.new_session_tickets += 1;
                        self.msg_type = msg_type;
                        self.rem = msg_len;
                    }
                    HANDSHAKE_KEY_UPDATE => {
                        if msg_len != 1 {
                            return Err(TlsError::BadRecord);
                        }
                        self.msg_type = msg_type;
                        self.rem = 1;
                    }
                    _ => return Err(TlsError::BadRecord),
                }
            }
            if self.rem > 0 && pos < bytes.len() {
                if self.msg_type == HANDSHAKE_KEY_UPDATE {
                    let req = bytes[pos];
                    pos += 1;
                    self.rem = 0;
                    if req != KEY_UPDATE_NOT_REQUESTED && req != KEY_UPDATE_REQUESTED {
                        return Err(TlsError::BadRecord);
                    }
                    // RFC 8446 §5.1: a KeyUpdate must align with the end of its record.
                    if pos != bytes.len() {
                        return Err(TlsError::BadRecord);
                    }
                    // Deliberate bug the exploration must find: peer's KeyUpdate ignored.
                    #[cfg(not(longshore_mutant = "tls_key_update_ignored"))]
                    rx.update_keys().map_err(|_| TlsError::Record)?;
                    #[cfg(longshore_mutant = "tls_key_update_ignored")]
                    let _ = rx;
                    if req == KEY_UPDATE_REQUESTED {
                        #[cfg(not(longshore_mutant = "tls_key_update_no_reply"))]
                        {
                            *tx_update_pending = true;
                        }
                        #[cfg(longshore_mutant = "tls_key_update_no_reply")]
                        let _ = tx_update_pending;
                    }
                } else {
                    let take = (bytes.len() - pos).min(self.rem as usize);
                    pos += take;
                    self.rem -= take as u32;
                }
            }
            // Likewise the type of a message already finished.
            if self.rem == 0 {
                self.msg_type = 0;
            }
        }
        Ok(())
    }
}
