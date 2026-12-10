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

use crate::record::wipe_slice;
use core::cell::RefCell;
use std::sync::Arc;

/// A TLS 1.3 traffic secret (32 bytes for SHA-256, 48 bytes for SHA-384),
/// wiped with volatile writes when dropped.
pub(super) struct Secret {
    bytes: [u8; 48],
    len: u8,
}

impl Secret {
    fn from_slice(src: &[u8]) -> Option<Secret> {
        if src.len() != 32 && src.len() != 48 {
            return None;
        }
        let mut bytes = [0u8; 48];
        bytes[..src.len()].copy_from_slice(src);
        Some(Secret {
            bytes,
            len: src.len() as u8,
        })
    }

    pub(super) fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe_slice(&mut self.bytes);
        self.len = 0;
    }
}

#[derive(Default)]
pub(super) struct Captured {
    pub(super) client: Option<Secret>,
    pub(super) server: Option<Secret>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Captured>> = const { RefCell::new(None) };
}

/// Scoped guard that clears the thread-local capture slot on exit or unwind.
struct CaptureGuard;

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        let _: Option<()> = ACTIVE
            .try_with(|slot| {
                *slot.borrow_mut() = None;
            })
            .ok();
    }
}

/// Run `f` while capturing `CLIENT_TRAFFIC_SECRET_0` and
/// `SERVER_TRAFFIC_SECRET_0` logged on this thread, storing any captured
/// secrets into `client` and `server`.
pub(super) fn capture<R>(
    client: &mut Option<Secret>,
    server: &mut Option<Secret>,
    f: impl FnOnce() -> R,
) -> R {
    ACTIVE.with(|slot| *slot.borrow_mut() = Some(Captured::default()));
    let _guard = CaptureGuard;
    let out = f();
    ACTIVE.with(|slot| {
        if let Some(mut captured) = slot.borrow_mut().take() {
            if let Some(s) = captured.client.take() {
                *client = Some(s);
            }
            if let Some(s) = captured.server.take() {
                *server = Some(s);
            }
        }
    });
    out
}

#[derive(Debug)]
struct CaptureKeyLog {
    inner: Arc<dyn rustls::KeyLog>,
}

impl rustls::KeyLog for CaptureKeyLog {
    fn log(&self, label: &str, client_random: &[u8], secret: &[u8]) {
        if label == "CLIENT_TRAFFIC_SECRET_0" || label == "SERVER_TRAFFIC_SECRET_0" {
            let _: Option<()> = ACTIVE
                .try_with(|slot| {
                    if let Ok(mut guard) = slot.try_borrow_mut() {
                        if let Some(captured) = guard.as_mut() {
                            if let Some(copied) = Secret::from_slice(secret) {
                                if label == "CLIENT_TRAFFIC_SECRET_0" {
                                    captured.client = Some(copied);
                                } else {
                                    captured.server = Some(copied);
                                }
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
