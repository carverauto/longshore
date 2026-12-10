// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Live S3 Object Lock verification binary (`Client` over HTTPS/HTTP).
//!
//!   object_lock_s3
//!
//! Without `S3_BUCKET`, creates a short-lived temporary bucket with Object Lock
//! enabled (`longshore-ol-verify-<epoch>-<pid>`) using `aws` CLI credentials
//! and deletes every object version, delete marker, and the bucket itself when
//! finished (including on mid-run failure, after waiting out the ~45s
//! `COMPLIANCE` retention window).
//!
//! With `S3_BUCKET` set, runs the same checks against that bucket using
//! `S3_ENDPOINT`, `S3_REGION`, `S3_ACCESS_KEY` (or `AWS_ACCESS_KEY_ID`),
//! `S3_SECRET_KEY` (or `AWS_SECRET_ACCESS_KEY`), `S3_SESSION_TOKEN` (or
//! `AWS_SESSION_TOKEN`), `S3_TLS` (`1` default), and `S3_PATH_STYLE` (`0`
//! default).

#[path = "../die.rs"]
mod die;

#[path = "object_lock_s3/aws.rs"]
mod aws;

#[path = "object_lock_s3/checks.rs"]
mod checks;

#[path = "object_lock_s3/checks_compliance.rs"]
mod checks_compliance;

#[path = "object_lock_s3/checks_lock.rs"]
mod checks_lock;

use aws::{load_config, verify_no_leftover_buckets, CleanupGuard};
use longshore::client::{Builder, Client};
use longshore::crypto::sha256;
use longshore::store::creds::Credentials;
use std::time::{SystemTime, UNIX_EPOCH};

const PAYLOAD_LEN: usize = 4096;
const BUFFER_SIZE: u32 = 64 * 1024;

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn build_client(cfg: &aws::Config) -> Result<Client, String> {
    let credentials = match cfg.creds.session_token.as_deref() {
        Some(token) if !token.is_empty() => {
            Credentials::with_session(&cfg.creds.access_key, &cfg.creds.secret_key, token)
        }
        _ => Credentials::new(&cfg.creds.access_key, &cfg.creds.secret_key),
    }
    .ok_or_else(|| "S3 credentials are empty, too long, or not printable ASCII".to_owned())?;
    let host = if cfg.path_style {
        cfg.endpoint.clone()
    } else {
        format!("{}.{}", cfg.bucket, cfg.endpoint)
    };
    Builder::new(&host, &cfg.region, credentials)
        .bucket_in_path(cfg.path_style.then(|| cfg.bucket.clone()))
        .tls(cfg.tls)
        .port(cfg.port)
        .connections(2)
        .buffers(2)
        .operations(2)
        .buffer_size(BUFFER_SIZE)
        .build()
        .map_err(|e| format!("Builder::build: {e}"))
}

fn make_payload() -> Vec<u8> {
    (0..PAYLOAD_LEN as u32)
        .map(|i| i.wrapping_mul(2_246_822_519).to_le_bytes()[2])
        .collect()
}

fn main() {
    if std::env::args()
        .nth(1)
        .is_some_and(|a| a == "--help" || a == "-h")
    {
        println!(
            "usage: object_lock_s3\n\
             Uses S3_* / AWS_* env vars, or creates a short-lived bucket via `aws` CLI \
             and cleans up unconditionally."
        );
        return;
    }

    let cfg = load_config();
    let mut guard = CleanupGuard::new(&cfg);
    println!(
        "target: bucket={} region={} endpoint={} tls={} path_style={} ephemeral={}",
        cfg.bucket, cfg.region, cfg.endpoint, cfg.tls, cfg.path_style, cfg.ephemeral
    );

    let client = match build_client(&cfg) {
        Ok(client) => client,
        Err(msg) => {
            guard.cleanup();
            die::die(&msg);
        }
    };
    let payload = make_payload();
    let digest = sha256(&payload);
    let prefix = format!("ol-verify-{}-{}", unix_now(), std::process::id());

    let (passed, failed) = checks::run_all(&client, &prefix, &payload, digest, &mut guard);
    drop(client);

    guard.cleanup();
    if cfg.ephemeral {
        verify_no_leftover_buckets(&cfg.bucket);
    }

    println!("summary: passed={passed} failed={failed}");
    if failed > 0 {
        die::die(format_args!("{failed} verification check(s) failed"));
    }
    println!("ok object_lock_s3");
}
