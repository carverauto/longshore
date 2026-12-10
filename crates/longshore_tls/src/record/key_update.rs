// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! RFC 8446 §7.2–7.3 TLS 1.3 traffic-key derivation for `KeyUpdate`.
//!
//! Every output length here (`12`, `16`, `32`, or `48`) is at most the suite's
//! hash length (`32` for SHA-256, `48` for SHA-384), so `HKDF-Expand-Label`
//! is a single HMAC block (`T(1) = HMAC(PRK, HkdfLabel || 0x01)`). With
//! `aws-lc` or `ring` this runs completely on the stack with zero heap
//! allocations.

use super::wipe::wipe_slice;
use super::{Direction, Provider, RecordError, Suite};

impl Direction {
    /// Store the TLS 1.3 application traffic secret corresponding to the
    /// currently installed keys so that [`Direction::update_keys`] can derive
    /// the next generation on `KeyUpdate` (RFC 8446 §7.2). Does not allocate.
    pub fn set_traffic_secret(&mut self, suite: Suite, secret: &[u8]) -> Result<(), RecordError> {
        if self.keyed.is_none() || self.suite != Some(suite) || secret.len() != suite.secret_len() {
            return Err(RecordError::BadKey);
        }
        wipe_slice(&mut self.secret);
        self.secret[..secret.len()].copy_from_slice(secret);
        self.has_secret = true;
        Ok(())
    }

    /// Whether a traffic secret is installed so [`Direction::update_keys`] can
    /// rotate keys without failing.
    #[must_use]
    pub fn can_update_keys(&self) -> bool {
        self.keyed.is_some() && self.suite.is_some() && self.has_secret
    }

    /// Number of TLS 1.3 `KeyUpdate` rotations applied to this direction.
    #[must_use]
    pub fn key_updates(&self) -> u64 {
        self.updates
    }

    /// Derive the next TLS 1.3 traffic secret, key and IV (RFC 8446 §7.2–7.3),
    /// install them in place, and reset the record sequence number to 0.
    ///
    /// Does not allocate for `aws-lc` or `ring`; with `rustls`, runs inside
    /// the allocation exception as `set_rustls_keys` does.
    pub fn update_keys(&mut self) -> Result<(), RecordError> {
        let provider = self.keyed.ok_or(RecordError::BadKey)?;
        let suite = self.suite.ok_or(RecordError::BadKey)?;
        if !self.has_secret {
            return Err(RecordError::BadKey);
        }
        let secret_len = suite.secret_len();
        let mut next = [0u8; 48];
        if !next_traffic_secret(suite, &self.secret[..secret_len], &mut next) {
            wipe_slice(&mut next);
            return Err(RecordError::BadKey);
        }

        let updated = match provider {
            Provider::AwsLc | Provider::Ring => {
                let mut key = [0u8; 32];
                let mut iv = [0u8; 12];
                let derived = derive_key_iv(suite, &next[..secret_len], &mut key, &mut iv);
                let ok = derived
                    && match provider {
                        Provider::AwsLc => self.aws_lc.init(suite, &key[..suite.key_len()]),
                        Provider::Ring => self.ring.init(suite, &key[..suite.key_len()]),
                        Provider::Rustls => false,
                    };
                wipe_slice(&mut key);
                if ok {
                    self.iv = iv;
                }
                wipe_slice(&mut iv);
                ok
            }
            Provider::Rustls => match self.rustls.update_from_secret(suite, &next[..secret_len]) {
                Some(iv) => {
                    self.iv = iv;
                    true
                }
                None => false,
            },
        };

        if !updated {
            wipe_slice(&mut next);
            self.clear();
            return Err(RecordError::BadKey);
        }
        self.secret[..secret_len].copy_from_slice(&next[..secret_len]);
        wipe_slice(&mut next);
        self.seq = 0;
        self.updates += 1;
        Ok(())
    }
}

/// `HKDF-Expand-Label(secret, "traffic upd", "", Hash.length)` (RFC 8446 §7.2).
/// Writes `suite.secret_len()` bytes into `out` and returns `true` on success.
pub(super) fn next_traffic_secret(suite: Suite, secret: &[u8], out: &mut [u8; 48]) -> bool {
    let n = suite.secret_len();
    if secret.len() != n {
        return false;
    }
    hkdf_expand_label(suite, secret, b"traffic upd", &mut out[..n])
}

/// Derive `(key, iv)` from a TLS 1.3 traffic secret (RFC 8446 §7.3).
/// Writes `suite.key_len()` bytes into `key` and 12 bytes into `iv`.
pub(crate) fn derive_key_iv(
    suite: Suite,
    secret: &[u8],
    key: &mut [u8; 32],
    iv: &mut [u8; 12],
) -> bool {
    if secret.len() != suite.secret_len() {
        return false;
    }
    let key_len = suite.key_len();
    hkdf_expand_label(suite, secret, b"key", &mut key[..key_len])
        && hkdf_expand_label(suite, secret, b"iv", iv)
}

/// `HKDF-Expand-Label(prk, label, "", out.len())` with `out.len() <= Hash.len`.
fn hkdf_expand_label(suite: Suite, prk: &[u8], label: &[u8], out: &mut [u8]) -> bool {
    const PREFIX: &[u8] = b"tls13 ";
    let full_label_len = PREFIX.len() + label.len();
    // HkdfLabel: u16 length (2) + u8 label_len (1) + "tls13 " (6) + label + u8 ctx_len=0 (1) + counter=1 (1).
    // Longest label here is "traffic upd" (11 bytes), total 22 bytes.
    let mut info = [0u8; 32];
    let msg_len = 2 + 1 + full_label_len + 1 + 1;
    if msg_len > info.len() || out.len() > suite.secret_len() {
        return false;
    }
    let out_len = out.len() as u16;
    info[0] = (out_len >> 8) as u8;
    info[1] = out_len as u8;
    info[2] = full_label_len as u8;
    info[3..3 + PREFIX.len()].copy_from_slice(PREFIX);
    info[3 + PREFIX.len()..3 + full_label_len].copy_from_slice(label);
    info[3 + full_label_len] = 0; // empty context
    info[4 + full_label_len] = 1; // HKDF-Expand counter byte 0x01

    let mut tag = [0u8; 48];
    let ok = hmac(suite, prk, &info[..msg_len], &mut tag);
    if ok {
        out.copy_from_slice(&tag[..out.len()]);
    }
    wipe_slice(&mut tag);
    ok
}

/// Compute `HMAC-SHA256` (Aes128Gcm) or `HMAC-SHA384` (Aes256Gcm) into
/// `out[..suite.secret_len()]`.
#[cfg(feature = "aws-lc")]
fn hmac(suite: Suite, key: &[u8], data: &[u8], out: &mut [u8; 48]) -> bool {
    let md = match suite {
        Suite::Aes128Gcm => unsafe { aws_lc_sys::EVP_sha256() },
        Suite::Aes256Gcm => unsafe { aws_lc_sys::EVP_sha384() },
    };
    let mut out_len = 0u32;
    // SAFETY: `md` is a valid static digest; `key`, `data`, and `out` are live
    // slices with `out.len() == 48 >= EVP_MD_size(md)`. AWS-LC's `HMAC` keeps
    // its `HMAC_CTX` on the stack, allocates nothing, and cleanses it on return.
    let ptr = unsafe {
        aws_lc_sys::HMAC(
            md,
            key.as_ptr().cast(),
            key.len(),
            data.as_ptr(),
            data.len(),
            out.as_mut_ptr(),
            &mut out_len,
        )
    };
    !ptr.is_null() && out_len as usize == suite.secret_len()
}

#[cfg(all(not(feature = "aws-lc"), feature = "ring"))]
fn hmac(suite: Suite, key: &[u8], data: &[u8], out: &mut [u8; 48]) -> bool {
    let alg = match suite {
        Suite::Aes128Gcm => ring::hmac::HMAC_SHA256,
        Suite::Aes256Gcm => ring::hmac::HMAC_SHA384,
    };
    let k = ring::hmac::Key::new(alg, key);
    let tag = ring::hmac::sign(&k, data);
    let bytes = tag.as_ref();
    if bytes.len() != suite.secret_len() {
        return false;
    }
    out[..bytes.len()].copy_from_slice(bytes);
    true
}

#[cfg(all(not(feature = "aws-lc"), not(feature = "ring"), feature = "rustls"))]
fn hmac(suite: Suite, key: &[u8], data: &[u8], out: &mut [u8; 48]) -> bool {
    use longshore_common::io::alloc_guard::allow_alloc;
    use rustls::crypto::ring::cipher_suite::{TLS13_AES_128_GCM_SHA256, TLS13_AES_256_GCM_SHA384};
    use rustls::crypto::tls13::OkmBlock;

    let Some(tls13) = (match suite {
        Suite::Aes128Gcm => TLS13_AES_128_GCM_SHA256.tls13(),
        Suite::Aes256Gcm => TLS13_AES_256_GCM_SHA384.tls13(),
    }) else {
        return false;
    };
    let okm = OkmBlock::new(key);
    allow_alloc(|| {
        let tag = tls13.hkdf_provider.hmac_sign(&okm, data);
        let bytes = tag.as_ref();
        if bytes.len() != suite.secret_len() {
            return false;
        }
        out[..bytes.len()].copy_from_slice(bytes);
        true
    })
}
