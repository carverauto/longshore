// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! AWS CLI credential export, ephemeral Object Lock bucket creation, and
//! unconditional cleanup guard.

use super::die::{die, OrDie};
use super::unix_now;
use std::process::Command;
use std::time::Duration;

/// Resolved S3 credentials (never printed or logged).
pub(super) struct AwsCreds {
    pub(super) access_key: String,
    pub(super) secret_key: String,
    pub(super) session_token: Option<String>,
}

/// Runtime store configuration.
pub(super) struct Config {
    pub(super) endpoint: String,
    pub(super) region: String,
    pub(super) bucket: String,
    pub(super) path_style: bool,
    pub(super) tls: bool,
    pub(super) port: u16,
    pub(super) creds: AwsCreds,
    pub(super) ephemeral: bool,
}

/// Unconditional cleanup guard for temporary S3 buckets and locked test versions.
pub(super) struct CleanupGuard {
    bucket: String,
    region: String,
    ephemeral: bool,
    compliance_until: Option<u64>,
    legal_holds: Vec<(String, String)>,
    cleaned: bool,
}

impl CleanupGuard {
    pub(super) fn new(cfg: &Config) -> Self {
        Self {
            bucket: cfg.bucket.clone(),
            region: cfg.region.clone(),
            ephemeral: cfg.ephemeral,
            compliance_until: None,
            legal_holds: Vec::new(),
            cleaned: false,
        }
    }

    pub(super) fn set_compliance_until(&mut self, retain_until: u64) {
        let next = self
            .compliance_until
            .map_or(retain_until, |cur| cur.max(retain_until));
        self.compliance_until = Some(next);
    }

    pub(super) fn track_legal_hold(&mut self, key: String, version_id: String) {
        self.legal_holds.push((key, version_id));
    }

    pub(super) fn clear_legal_hold_tracked(&mut self, key: &str, version_id: &str) {
        self.legal_holds
            .retain(|(k, v)| !(k == key && v == version_id));
    }

    pub(super) fn cleanup(&mut self) {
        if self.cleaned || !self.ephemeral {
            self.cleaned = true;
            return;
        }
        self.cleaned = true;
        cleanup_ephemeral_bucket(
            &self.bucket,
            &self.region,
            self.compliance_until,
            &self.legal_holds,
        );
    }
}

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        self.cleanup();
    }
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn run_aws(args: &[&str]) -> Result<String, String> {
    let out = Command::new("aws")
        .args(args)
        .output()
        .map_err(|e| format!("failed to run aws CLI: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("aws {} failed: {}", args.join(" "), stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn creds_from_aws_cli() -> AwsCreds {
    let text = run_aws(&[
        "configure",
        "export-credentials",
        "--format",
        "env-no-export",
    ])
    .or_die("export AWS credentials via aws CLI");
    let mut access_key = None;
    let mut secret_key = None;
    let mut session_token = None;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("AWS_ACCESS_KEY_ID=") {
            access_key = Some(v.trim().to_owned());
        } else if let Some(v) = line.strip_prefix("AWS_SECRET_ACCESS_KEY=") {
            secret_key = Some(v.trim().to_owned());
        } else if let Some(v) = line.strip_prefix("AWS_SESSION_TOKEN=") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                session_token = Some(trimmed.to_owned());
            }
        }
    }
    AwsCreds {
        access_key: access_key.or_die("AWS_ACCESS_KEY_ID from aws CLI"),
        secret_key: secret_key.or_die("AWS_SECRET_ACCESS_KEY from aws CLI"),
        session_token,
    }
}

fn resolve_creds() -> AwsCreds {
    if let (Some(ak), Some(sk)) = (
        env_nonempty("S3_ACCESS_KEY").or_else(|| env_nonempty("AWS_ACCESS_KEY_ID")),
        env_nonempty("S3_SECRET_KEY").or_else(|| env_nonempty("AWS_SECRET_ACCESS_KEY")),
    ) {
        let token = env_nonempty("S3_SESSION_TOKEN").or_else(|| env_nonempty("AWS_SESSION_TOKEN"));
        return AwsCreds {
            access_key: ak,
            secret_key: sk,
            session_token: token,
        };
    }
    creds_from_aws_cli()
}

fn resolve_region() -> String {
    if let Some(r) = env_nonempty("S3_REGION").or_else(|| env_nonempty("AWS_REGION")) {
        return r;
    }
    run_aws(&["configure", "get", "region"])
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "us-east-1".to_owned())
}

fn create_temp_bucket(bucket: &str, region: &str) {
    let mut args = vec![
        "s3api",
        "create-bucket",
        "--bucket",
        bucket,
        "--region",
        region,
        "--object-lock-enabled-for-bucket",
    ];
    let location = format!("LocationConstraint={region}");
    if region != "us-east-1" {
        args.push("--create-bucket-configuration");
        args.push(&location);
    }
    let _: String = run_aws(&args).or_die("create temporary Object Lock bucket");
}

pub(super) fn load_config() -> Config {
    let region = resolve_region();
    let creds = resolve_creds();
    let tls = env_nonempty("S3_TLS").is_none_or(|v| v != "0");
    let port = env_nonempty("S3_PORT")
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(if tls { 443 } else { 80 });
    let path_style = env_nonempty("S3_PATH_STYLE").is_some_and(|v| v == "1");
    let endpoint =
        env_nonempty("S3_ENDPOINT").unwrap_or_else(|| format!("s3.{region}.amazonaws.com"));

    if let Some(bucket) = env_nonempty("S3_BUCKET") {
        return Config {
            endpoint,
            region,
            bucket,
            path_style,
            tls,
            port,
            creds,
            ephemeral: false,
        };
    }

    let bucket = format!("longshore-ol-verify-{}-{}", unix_now(), std::process::id());
    create_temp_bucket(&bucket, &region);
    Config {
        endpoint,
        region,
        bucket,
        path_style,
        tls,
        port,
        creds,
        ephemeral: true,
    }
}

fn list_versions_query(bucket: &str, region: &str, query: &str) -> Vec<(String, String)> {
    let Ok(out) = run_aws(&[
        "s3api",
        "list-object-versions",
        "--bucket",
        bucket,
        "--region",
        region,
        "--query",
        query,
        "--output",
        "text",
    ]) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for line in out.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == "None" {
            continue;
        }
        if let Some((key, vid)) = trimmed.split_once('\t') {
            items.push((key.to_owned(), vid.to_owned()));
        }
    }
    items
}

fn delete_all_versions_in(bucket: &str, region: &str, items: &[(String, String)]) {
    for (key, vid) in items {
        let mut attempts = 0u32;
        while attempts < 5 {
            let res = run_aws(&[
                "s3api",
                "delete-object",
                "--bucket",
                bucket,
                "--region",
                region,
                "--key",
                key,
                "--version-id",
                vid,
                "--bypass-governance-retention",
            ]);
            if res.is_ok() {
                break;
            }
            attempts += 1;
            std::thread::sleep(Duration::from_secs(2));
        }
    }
}

fn cleanup_ephemeral_bucket(
    bucket: &str,
    region: &str,
    compliance_until: Option<u64>,
    legal_holds: &[(String, String)],
) {
    if let Some(until) = compliance_until {
        let now = unix_now();
        let target = until.saturating_add(3);
        if now < target {
            let wait_secs = target - now;
            println!("cleanup: waiting {wait_secs}s for COMPLIANCE retention expiry...");
            std::thread::sleep(Duration::from_secs(wait_secs));
        }
    }
    for (key, vid) in legal_holds {
        if let Err(e) = run_aws(&[
            "s3api",
            "put-object-legal-hold",
            "--bucket",
            bucket,
            "--region",
            region,
            "--key",
            key,
            "--version-id",
            vid,
            "--legal-hold",
            "Status=OFF",
        ]) {
            eprintln!("cleanup legal hold warning ({key}): {e}");
        }
    }
    let versions = list_versions_query(bucket, region, "Versions[].[Key,VersionId]");
    delete_all_versions_in(bucket, region, &versions);
    let markers = list_versions_query(bucket, region, "DeleteMarkers[].[Key,VersionId]");
    delete_all_versions_in(bucket, region, &markers);
    match run_aws(&[
        "s3api",
        "delete-bucket",
        "--bucket",
        bucket,
        "--region",
        region,
    ]) {
        Ok(_) => println!("cleanup: deleted temporary bucket {bucket}"),
        Err(e) => eprintln!("cleanup warning: {e}"),
    }
}

pub(super) fn verify_no_leftover_buckets(expected_deleted: &str) {
    let list = run_aws(&[
        "s3api",
        "list-buckets",
        "--query",
        "Buckets[].Name",
        "--output",
        "text",
    ])
    .or_die("aws s3api list-buckets");
    let leftover: Vec<&str> = list
        .split_whitespace()
        .filter(|name| *name == expected_deleted || name.starts_with("longshore-ol-verify-"))
        .collect();
    if !leftover.is_empty() {
        die(format_args!("leftover test buckets remain: {leftover:?}"));
    }
    println!("cleanup: verified zero leftover longshore-ol-verify-* buckets");
}
