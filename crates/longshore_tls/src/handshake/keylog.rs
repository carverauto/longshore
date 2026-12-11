// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Capturing TLS 1.3 application traffic secrets during a rustls handshake.
//!
//! `rustls::ExtractedSecrets` exposes only the derived AEAD key and IV, not the
//! `application_traffic_secret_0` required by RFC 8446 §7.2 to derive updated
//! keys on `KeyUpdate`. Installing a wrapper around `KeyLog` on every config
//! captures `CLIENT_TRAFFIC_SECRET_0` and `SERVER_TRAFFIC_SECRET_0` into a
//! thread-local slot scoped strictly to `Handshake::read`, forwarding all
//! entries to any caller-supplied `KeyLog`.
//!
//! A secret is never moved out of where it lies. A move in Rust copies the
//! bytes and leaves the source as it was, so a moved secret would stay
//! readable at its old address. Secrets are copied in with [`Secret::set`] and
//! out with [`Secret::move_to`], which wipes the source.

use crate::record::wipe_slice;
use core::cell::RefCell;
use std::sync::Arc;

/// A TLS 1.3 traffic secret (32 bytes for SHA-256, 48 bytes for SHA-384), or
/// none. Wiped with volatile writes when replaced, moved out or dropped.
pub(super) struct Secret {
    bytes: [u8; 48],
    len: u8,
}

impl Secret {
    const NONE: Secret = Secret {
        bytes: [0; 48],
        len: 0,
    };

    /// Copy `src` in, if it is a traffic secret's length.
    fn set(&mut self, src: &[u8]) {
        if src.len() != 32 && src.len() != 48 {
            return;
        }
        self.wipe();
        self.bytes[..src.len()].copy_from_slice(src);
        self.len = src.len() as u8;
    }

    /// The secret, if one is held.
    pub(super) fn get(&self) -> Option<&[u8]> {
        (self.len > 0).then(|| &self.bytes[..self.len as usize])
    }

    /// Copy the secret, if one is held, into `dst` and wipe it here.
    fn move_to(&mut self, dst: &mut Secret) {
        if let Some(bytes) = self.get() {
            dst.set(bytes);
        }
        self.wipe();
    }

    fn wipe(&mut self) {
        wipe_slice(&mut self.bytes);
        self.len = 0;
    }

    #[cfg(test)]
    fn is_wiped(&self) -> bool {
        self.len == 0 && self.bytes.iter().all(|b| *b == 0)
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.wipe();
    }
}

/// The two application traffic secrets of one handshake.
pub(super) struct Secrets {
    pub(super) client: Secret,
    pub(super) server: Secret,
}

impl Secrets {
    pub(super) const NONE: Secrets = Secrets {
        client: Secret::NONE,
        server: Secret::NONE,
    };

    fn wipe(&mut self) {
        self.client.wipe();
        self.server.wipe();
    }
}

/// Where `CaptureKeyLog` puts the secrets while `active`.
struct Slot {
    active: bool,
    secrets: Secrets,
}

thread_local! {
    static SLOT: RefCell<Slot> = const {
        RefCell::new(Slot {
            active: false,
            secrets: Secrets::NONE,
        })
    };
}

/// Scoped guard that wipes the thread-local capture slot on exit or unwind.
struct CaptureGuard;

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        let _: Option<()> = SLOT
            .try_with(|slot| {
                if let Ok(mut slot) = slot.try_borrow_mut() {
                    slot.active = false;
                    slot.secrets.wipe();
                }
            })
            .ok();
    }
}

/// Run `f` while capturing `CLIENT_TRAFFIC_SECRET_0` and
/// `SERVER_TRAFFIC_SECRET_0` logged on this thread. Any captured secret is
/// copied into `into`, and the slot is wiped before this returns.
pub(super) fn capture<R>(into: &mut Secrets, f: impl FnOnce() -> R) -> R {
    SLOT.with(|slot| {
        let mut slot = slot.borrow_mut();
        slot.secrets.wipe();
        slot.active = true;
    });
    let _guard = CaptureGuard;
    let out = f();
    SLOT.with(|slot| {
        let mut slot = slot.borrow_mut();
        slot.secrets.client.move_to(&mut into.client);
        slot.secrets.server.move_to(&mut into.server);
    });
    out
}

#[derive(Debug)]
struct CaptureKeyLog {
    inner: Arc<dyn rustls::KeyLog>,
}

impl rustls::KeyLog for CaptureKeyLog {
    fn log(&self, label: &str, client_random: &[u8], secret: &[u8]) {
        let client = label == "CLIENT_TRAFFIC_SECRET_0";
        if client || label == "SERVER_TRAFFIC_SECRET_0" {
            let _: Option<()> = SLOT
                .try_with(|slot| {
                    if let Ok(mut slot) = slot.try_borrow_mut() {
                        if slot.active {
                            if client {
                                slot.secrets.client.set(secret);
                            } else {
                                slot.secrets.server.set(secret);
                            }
                        }
                    }
                })
                .ok();
        }
        if self.inner.will_log(label) {
            self.inner.log(label, client_random, secret);
        }
    }

    fn will_log(&self, label: &str) -> bool {
        label == "CLIENT_TRAFFIC_SECRET_0"
            || label == "SERVER_TRAFFIC_SECRET_0"
            || self.inner.will_log(label)
    }
}

/// Wrap `inner` so TLS 1.3 application traffic secrets are captured during
/// `Handshake::read` while preserving any caller-installed `KeyLog`.
pub(super) fn wrap(inner: Arc<dyn rustls::KeyLog>) -> Arc<dyn rustls::KeyLog> {
    Arc::new(CaptureKeyLog { inner })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_a_secret_out_wipes_where_it_was() {
        let mut from = Secret::NONE;
        from.set(&[0x5a; 48]);
        let mut to = Secret::NONE;
        from.move_to(&mut to);
        assert!(from.is_wiped());
        assert_eq!(to.get(), Some(&[0x5a; 48][..]));
    }

    #[test]
    fn moving_nothing_keeps_what_the_destination_holds() {
        let mut to = Secret::NONE;
        to.set(&[1; 32]);
        let mut empty = Secret::NONE;
        empty.move_to(&mut to);
        assert_eq!(to.get(), Some(&[1; 32][..]));
    }

    #[test]
    fn the_capture_slot_holds_no_secret_after_a_capture() {
        let log = wrap(Arc::new(rustls::NoKeyLog));
        let mut into = Secrets::NONE;
        capture(&mut into, || {
            log.log("CLIENT_TRAFFIC_SECRET_0", &[], &[0x11; 32]);
            log.log("SERVER_TRAFFIC_SECRET_0", &[], &[0x22; 32]);
        });
        assert_eq!(into.client.get(), Some(&[0x11; 32][..]));
        assert_eq!(into.server.get(), Some(&[0x22; 32][..]));
        SLOT.with(|slot| {
            let slot = slot.borrow();
            assert!(!slot.active);
            assert!(
                slot.secrets.client.is_wiped(),
                "client secret left in the slot"
            );
            assert!(
                slot.secrets.server.is_wiped(),
                "server secret left in the slot"
            );
        });
    }

    #[test]
    fn nothing_is_captured_outside_a_capture() {
        let log = wrap(Arc::new(rustls::NoKeyLog));
        log.log("CLIENT_TRAFFIC_SECRET_0", &[], &[0x11; 32]);
        SLOT.with(|slot| assert!(slot.borrow().secrets.client.is_wiped()));
    }
}
