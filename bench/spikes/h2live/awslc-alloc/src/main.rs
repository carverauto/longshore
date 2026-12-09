// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0
//! Does aws-lc allocate after setup? Counts OPENSSL_malloc/realloc/free through
//! CRYPTO_set_mem_functions across: per-record IV set, streaming AEAD open in chunks,
//! rekey with a NULL cipher, and wipe (zero-key rekey + EVP_CTRL_INIT).
use aws_lc_sys::*;
use std::ffi::{c_char, c_int, c_void};
use std::fs::File;
use std::io::Read;
use std::ptr::null;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

static M: AtomicUsize = AtomicUsize::new(0);
static R: AtomicUsize = AtomicUsize::new(0);
static F: AtomicUsize = AtomicUsize::new(0);
extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
}
unsafe extern "C" fn hm(n: usize, _: *const c_char, _: c_int) -> *mut c_void {
    M.fetch_add(1, Relaxed);
    malloc(n)
}
unsafe extern "C" fn hr(p: *mut c_void, n: usize, _: *const c_char, _: c_int) -> *mut c_void {
    R.fetch_add(1, Relaxed);
    realloc(p, n)
}
unsafe extern "C" fn hf(p: *mut c_void, _: *const c_char, _: c_int) {
    if !p.is_null() {
        F.fetch_add(1, Relaxed);
    }
    free(p)
}

fn snap() -> (usize, usize, usize) {
    (M.load(Relaxed), R.load(Relaxed), F.load(Relaxed))
}
fn diff(a: (usize, usize, usize)) -> String {
    let b = snap();
    format!(
        "malloc={} realloc={} free={}",
        b.0 - a.0,
        b.1 - a.1,
        b.2 - a.2
    )
}

unsafe fn seal(
    c: *const EVP_CIPHER,
    key: &[u8],
    iv: &[u8],
    aad: &[u8],
    pt: &[u8],
) -> (Vec<u8>, [u8; 16]) {
    let ctx = EVP_CIPHER_CTX_new();
    assert_eq!(
        EVP_CipherInit_ex(
            ctx,
            c,
            null::<ENGINE>() as *mut _,
            key.as_ptr(),
            iv.as_ptr(),
            1
        ),
        1
    );
    let mut n = 0;
    assert_eq!(
        EVP_EncryptUpdate(
            ctx,
            std::ptr::null_mut(),
            &mut n,
            aad.as_ptr(),
            aad.len() as c_int
        ),
        1
    );
    let mut out = vec![0u8; pt.len()];
    assert_eq!(
        EVP_EncryptUpdate(
            ctx,
            out.as_mut_ptr(),
            &mut n,
            pt.as_ptr(),
            pt.len() as c_int
        ),
        1
    );
    let mut tag = [0u8; 16];
    assert_eq!(
        EVP_EncryptFinal_ex(ctx, out.as_mut_ptr().add(n as usize), &mut n),
        1
    );
    assert_eq!(
        EVP_CIPHER_CTX_ctrl(
            ctx,
            EVP_CTRL_AEAD_GET_TAG as c_int,
            16,
            tag.as_mut_ptr() as *mut c_void
        ),
        1
    );
    EVP_CIPHER_CTX_free(ctx);
    (out, tag)
}

fn random_bytes(r: &mut File, len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).expect("read /dev/urandom");
    buf
}

unsafe fn run(name: &str, c: *const EVP_CIPHER, klen: usize) {
    let mut urandom = File::open("/dev/urandom").expect("open /dev/urandom");
    let key1 = random_bytes(&mut urandom, klen);
    let key2 = random_bytes(&mut urandom, klen);
    let zero = vec![0u8; klen];
    let iv = random_bytes(&mut urandom, 12);
    drop(urandom);
    let aad = [23u8, 3, 3, 0x40, 0x11];
    let pt: Vec<u8> = (0..16385u32).map(|i| (i * 31) as u8).collect();
    let (ct1, tag1) = seal(c, &key1, &iv, &aad, &pt);
    let (ct2, tag2) = seal(c, &key2, &iv, &aad, &pt);

    let s = snap();
    let ctx = EVP_CIPHER_CTX_new();
    assert_eq!(
        EVP_CipherInit_ex(ctx, c, std::ptr::null_mut(), key1.as_ptr(), iv.as_ptr(), 0),
        1
    );
    let setup = diff(s);

    let open = |ctx: *mut EVP_CIPHER_CTX, ct: &[u8], tag: &[u8; 16], chunk: usize| -> bool {
        let mut n = 0;
        assert_eq!(
            EVP_CipherInit_ex(ctx, null(), std::ptr::null_mut(), null(), iv.as_ptr(), 0),
            1
        );
        assert_eq!(
            EVP_DecryptUpdate(
                ctx,
                std::ptr::null_mut(),
                &mut n,
                aad.as_ptr(),
                aad.len() as c_int
            ),
            1
        );
        let mut out = [0u8; 16385];
        let mut at = 0;
        for piece in ct.chunks(chunk) {
            assert_eq!(
                EVP_DecryptUpdate(
                    ctx,
                    out.as_mut_ptr().add(at),
                    &mut n,
                    piece.as_ptr(),
                    piece.len() as c_int
                ),
                1
            );
            at += n as usize;
        }
        assert_eq!(
            EVP_CIPHER_CTX_ctrl(
                ctx,
                EVP_CTRL_AEAD_SET_TAG as c_int,
                16,
                tag.as_ptr() as *mut c_void
            ),
            1
        );
        let ok = EVP_DecryptFinal_ex(ctx, out.as_mut_ptr().add(at), &mut n) == 1;
        ok && at + n as usize == pt.len() && out[..] == pt[..]
    };

    let s = snap();
    let mut ok = true;
    for chunk in [1usize, 7, 1000, 4096, 16385] {
        ok &= open(ctx, &ct1, &tag1, chunk);
    }
    let opens = diff(s);
    let mut bad = tag1;
    bad[0] ^= 1;
    let s = snap();
    let rejected = !open(ctx, &ct1, &bad, 1000);
    let reject = diff(s);

    let s = snap();
    assert_eq!(
        EVP_CipherInit_ex(
            ctx,
            null(),
            std::ptr::null_mut(),
            key2.as_ptr(),
            iv.as_ptr(),
            0
        ),
        1
    );
    let rekey = diff(s);
    let s = snap();
    let ok2 = open(ctx, &ct2, &tag2, 1000);
    let after_rekey_open = diff(s);

    let s = snap();
    let r1 = EVP_CipherInit_ex(ctx, null(), std::ptr::null_mut(), zero.as_ptr(), null(), -1);
    let r2 = EVP_CIPHER_CTX_ctrl(ctx, EVP_CTRL_INIT as c_int, 0, std::ptr::null_mut());
    let wipe = diff(s);
    let s = snap();
    assert_eq!(
        EVP_CipherInit_ex(
            ctx,
            null(),
            std::ptr::null_mut(),
            key1.as_ptr(),
            iv.as_ptr(),
            0
        ),
        1
    );
    let ok3 = open(ctx, &ct1, &tag1, 4096);
    let reuse = diff(s);
    let s = snap();
    EVP_CIPHER_CTX_free(ctx);
    let freed = diff(s);
    println!("{name}: setup[{setup}] opens(5 chunkings, ok={ok})[{opens}] bad_tag(rejected={rejected})[{reject}] rekey_null_cipher[{rekey}] open_after_rekey(ok={ok2})[{after_rekey_open}] wipe(zero_key={r1}, ctrl_init={r2})[{wipe}] rekey_after_wipe+open(ok={ok3})[{reuse}] ctx_free[{freed}]");
}

fn main() {
    unsafe {
        assert_eq!(
            CRYPTO_set_mem_functions(Some(hm), Some(hr), Some(hf)),
            1,
            "mem hooks refused"
        );
        run("AES-128-GCM", EVP_aes_128_gcm(), 16);
        run("AES-256-GCM", EVP_aes_256_gcm(), 32);
        run("CHACHA20-POLY1305", EVP_chacha20_poly1305(), 32);
    }
}
