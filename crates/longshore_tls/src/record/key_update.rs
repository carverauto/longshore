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
        let Some(mut next) = next_traffic_secret(suite, &self.secret[..secret_len]) else {
            return Err(RecordError::BadKey);
        };

        let updated = match provider {
            Provider::AwsLc | Provider::Ring => match derive_key_iv(suite, &next[..secret_len]) {
                Some((mut key, mut iv)) => {
                    let ok = match provider {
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
                None => false,
            },
            Provider::Rustls => match self.rustls.update_from_secret(suite, &next[..secret_len]) {
                Some(mut iv) => {
                    self.iv = iv;
                    wipe_slice(&mut iv);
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
/// Returns a 48-byte buffer whose prefix `..suite.secret_len()` holds the next
/// traffic secret (trailing bytes, if any, are zero).
pub(super) fn next_traffic_secret(suite: Suite, secret: &[u8]) -> Option<[u8; 48]> {
    let n = suite.secret_len();
    if secret.len() != n {
        return None;
    }
    hkdf_expand_label::<48>(suite, secret, b"traffic upd", n)
}

/// Derive `(key, iv)` from a TLS 1.3 traffic secret (RFC 8446 §7.3).
/// The returned `key` holds `suite.key_len()` derived bytes in its prefix
/// (trailing bytes, if any, are zero), and `iv` holds the 12-byte IV.
pub(crate) fn derive_key_iv(suite: Suite, secret: &[u8]) -> Option<([u8; 32], [u8; 12])> {
    if secret.len() != suite.secret_len() {
        return None;
    }
    let mut key = hkdf_expand_label::<32>(suite, secret, b"key", suite.key_len())?;
    let Some(iv) = hkdf_expand_label::<12>(suite, secret, b"iv", 12) else {
        wipe_slice(&mut key);
        return None;
    };
    Some((key, iv))
}

/// `HKDF-Expand-Label(prk, label, "", out_len)` with `out_len <= N <= 48` and
/// `out_len <= Hash.len`. Returns an `N`-byte buffer whose prefix `..out_len`
/// holds the derived bytes (any trailing bytes in `out_len..N` are zero).
fn hkdf_expand_label<const N: usize>(
    suite: Suite,
    prk: &[u8],
    label: &[u8],
    out_len: usize,
) -> Option<[u8; N]> {
    const PREFIX: &[u8] = b"tls13 ";
    let full_label_len = PREFIX.len() + label.len();
    // HkdfLabel: u16 length (2) + u8 label_len (1) + "tls13 " (6) + label + u8 ctx_len=0 (1) + counter=1 (1).
    // Longest label here is "traffic upd" (11 bytes), total 22 bytes.
    let mut info = [0u8; 32];
    let msg_len = 2 + 1 + full_label_len + 1 + 1;
    if msg_len > info.len() || out_len > N || out_len > suite.secret_len() || N > 48 {
        return None;
    }
    let len_u16 = out_len as u16;
    info[0] = (len_u16 >> 8) as u8;
    info[1] = len_u16 as u8;
    info[2] = full_label_len as u8;
    info[3..3 + PREFIX.len()].copy_from_slice(PREFIX);
    info[3 + PREFIX.len()..3 + full_label_len].copy_from_slice(label);
    info[3 + full_label_len] = 0; // empty context
    info[4 + full_label_len] = 1; // HKDF-Expand counter byte 0x01

    let mut tag = hmac(suite, prk, &info[..msg_len])?;
    let derived = tag.get(..N).and_then(|s| <[u8; N]>::try_from(s).ok());
    wipe_slice(&mut tag);
    let mut out = derived?;
    if out_len < N {
        wipe_slice(&mut out[out_len..]);
    }
    Some(out)
}

/// Compute `HMAC-SHA256` (Aes128Gcm) or `HMAC-SHA384` (Aes256Gcm), returning a
/// 48-byte buffer whose prefix `..suite.secret_len()` holds the digest.
#[cfg(feature = "aws-lc")]
fn hmac(suite: Suite, key: &[u8], data: &[u8]) -> Option<[u8; 48]> {
    let md = match suite {
        Suite::Aes128Gcm => unsafe { aws_lc_sys::EVP_sha256() },
        Suite::Aes256Gcm => unsafe { aws_lc_sys::EVP_sha384() },
    };
    let mut out = core::mem::MaybeUninit::<[u8; 48]>::uninit();
    let mut out_len = 0u32;
    // SAFETY: `md` is a valid static digest; `key` and `data` are live slices;
    // `out` has 48 writable bytes (`>= EVP_MD_size(md)`). AWS-LC's `HMAC`
    // keeps its `HMAC_CTX` on the stack, allocates nothing, and cleanses it on
    // return.
    let ptr = unsafe {
        aws_lc_sys::HMAC(
            md,
            key.as_ptr().cast(),
            key.len(),
            data.as_ptr(),
            data.len(),
            out.as_mut_ptr().cast::<u8>(),
            &mut out_len,
        )
    };
    let n = suite.secret_len();
    if ptr.is_null() || out_len as usize != n || n > 48 {
        super::wipe::wipe_bytes(&mut out);
        return None;
    }
    // SAFETY: `HMAC` initialized `out[..n]` (`n <= 48`); zeroing any remaining
    // bytes in `n..48` initializes the full `[u8; 48]` before `assume_init`.
    unsafe {
        if n < 48 {
            out.as_mut_ptr().cast::<u8>().add(n).write_bytes(0, 48 - n);
        }
        Some(out.assume_init())
    }
}

#[cfg(all(not(feature = "aws-lc"), feature = "ring"))]
fn hmac(suite: Suite, key: &[u8], data: &[u8]) -> Option<[u8; 48]> {
    let alg = match suite {
        Suite::Aes128Gcm => ring::hmac::HMAC_SHA256,
        Suite::Aes256Gcm => ring::hmac::HMAC_SHA384,
    };
    let k = ring::hmac::Key::new(alg, key);
    let tag = ring::hmac::sign(&k, data);
    let bytes = tag.as_ref();
    if bytes.len() != suite.secret_len() {
        return None;
    }
    Some(core::array::from_fn(|i| bytes.get(i).copied().unwrap_or(0)))
}

#[cfg(all(not(feature = "aws-lc"), not(feature = "ring"), feature = "rustls"))]
fn hmac(suite: Suite, key: &[u8], data: &[u8]) -> Option<[u8; 48]> {
    use longshore_common::io::alloc_guard::allow_alloc;
    use rustls::crypto::ring::cipher_suite::{TLS13_AES_128_GCM_SHA256, TLS13_AES_256_GCM_SHA384};
    use rustls::crypto::tls13::OkmBlock;

    let tls13 = match suite {
        Suite::Aes128Gcm => TLS13_AES_128_GCM_SHA256.tls13(),
        Suite::Aes256Gcm => TLS13_AES_256_GCM_SHA384.tls13(),
    }?;
    let okm = OkmBlock::new(key);
    allow_alloc(|| {
        let tag = tls13.hkdf_provider.hmac_sign(&okm, data);
        let bytes = tag.as_ref();
        if bytes.len() != suite.secret_len() {
            return None;
        }
        Some(core::array::from_fn(|i| bytes.get(i).copied().unwrap_or(0)))
    })
}
