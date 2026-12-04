// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a node is started from: its file and its environment read, and
//! what its shards share read once (`build::Shared`): the settings, the
//! credentials of the origins (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`
//! and, for temporary ones, `AWS_SESSION_TOKEN`), the key table, the
//! modes, the certificate, and the nameservers of `/etc/resolv.conf`.

use crate::boot::{boot_id, run_id};
use crate::build::Shared;
use crate::pem;
use crate::program::Program;
use longshore_s3::creds::Credentials;
use longshore_s3::shards::Node;
use longshore_s3_cache::membership::Membership;
use longshore_s3_cache::settings::Settings;
use std::ffi::OsString;
use std::net::SocketAddr;
use std::sync::Arc;

/// What a node of the file `text` shares, in an environment of `vars`.
pub fn shared(text: &[u8], vars: &[(OsString, OsString)]) -> Result<Shared, String> {
    let (program, rest) = Program::read(text).map_err(|e| e.to_string())?;
    let settings = settings(&program, &rest, vars)?;
    let var = |name: &str| {
        vars.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.to_string_lossy().into_owned())
    };
    let credentials = match (var("AWS_ACCESS_KEY_ID"), var("AWS_SECRET_ACCESS_KEY")) {
        (Some(id), Some(secret)) => Some(
            match var("AWS_SESSION_TOKEN") {
                Some(token) => Credentials::with_session(&id, &secret, &token),
                None => Credentials::new(&id, &secret),
            }
            .ok_or_else(|| "the origins' credentials do not read".to_string())?,
        ),
        _ => None,
    };
    let read = |path: &Option<String>| -> Result<Option<Vec<u8>>, String> {
        path.as_ref()
            .map(|p| std::fs::read(p).map_err(|e| format!("{p}: {e}")))
            .transpose()
    };
    let keys_text = read(&program.keys_file)?;
    let modes_text = read(&program.modes_file)?;
    let tls = match (&program.tls_cert, &program.tls_key) {
        (Some(cert), Some(key)) => Some(certificate(cert, key)?),
        _ => None,
    };
    let conf = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    // As many as a resolver takes: glibc reads up to three, and a resolver
    // given more refuses to be built, which would stop every core.
    let nameservers = longshore_dns::codec::parse_resolv_conf(&conf)
        .into_iter()
        .take(longshore_dns::resolver::SERVERS_MAX)
        .map(|ip| SocketAddr::new(ip, 53))
        .collect();
    let own = Node::new(program.name.as_bytes(), None, &program.ports())
        .ok_or_else(|| format!("`{}` cannot name a node", program.name))?;
    Ok(Shared {
        program,
        settings,
        membership: Arc::new(Membership::new()),
        own,
        credentials,
        keys_text,
        modes_text,
        tls,
        nameservers,
        boot: boot_id(),
        run: run_id(),
    })
}

/// The cache's settings: its defaults, the file's lines that are not the
/// program's, then the environment; `origins.count` the origins given,
/// unless the settings say it themselves, when it must agree.
fn settings(
    program: &Program,
    rest: &[u8],
    vars: &[(OsString, OsString)],
) -> Result<Settings, String> {
    let origins = program.origins.len();
    let named = |line: &&[u8]| {
        let line = String::from_utf8_lossy(line);
        let line = line
            .split('#')
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        line.split('=')
            .next()
            .is_some_and(|n| n.trim() == "origins.count")
    };
    let said = rest.split(|b| *b == b'\n').any(|line| named(&line))
        || vars
            .iter()
            .any(|(k, _)| k == "LONGSHORE_CACHE_ORIGINS_COUNT");
    let mut text = rest.to_vec();
    if !said && origins > 0 {
        text.extend_from_slice(format!("origins.count = {origins}\n").as_bytes());
    }
    let settings = Settings::defaults()
        .with_file(&text)
        .and_then(|s| s.with_env(vars.iter().cloned()))
        .map_err(|e| e.to_string())?;
    match settings.value("origins.count") {
        Some(n) if n == origins as u64 => Ok(settings),
        _ => Err(format!("origins.count, and {origins} origins given")),
    }
}

/// The chain of the PEM file `cert` and the key of the PEM file `key`.
fn certificate(cert: &str, key: &str) -> Result<(Vec<Vec<u8>>, Vec<u8>), String> {
    let text = |path: &str| std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"));
    let chain = pem::blocks(&text(cert)?).filter(|c| !c.is_empty());
    let chain = chain.ok_or_else(|| format!("{cert}: no certificate"))?;
    let keys = pem::blocks(&text(key)?).unwrap_or_default();
    let key = keys
        .into_iter()
        .next()
        .ok_or_else(|| format!("{key}: no key"))?;
    Ok((chain, key))
}
