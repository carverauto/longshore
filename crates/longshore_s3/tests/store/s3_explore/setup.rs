// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The world every exploration of the store starts from: the in-tree
//! server allowing the first key, the store reading its credentials from
//! a file it rereads, a heartbeat, on one simulated `Io` with no faults.

use crate::creds_world::{
    limits, ADDR, BUF, CONNS, CREDS_BUF, CREDS_TOKEN, HEARTBEAT, KEY_A, MS, REREAD_MS,
};
use longshore_common::io::{Completions, FileId, Io, Op, Sock, Token};
use longshore_common::sim::choose::Chooser;
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::client;
use longshore_http_client::server::{self, Server};
use longshore_s3::creds::Credentials;
use longshore_s3::s3::{Config, CredentialsFile, Endpoint, Validate, S3};
use std::net::SocketAddr;

/// The simulator, the store (at most `attempts_max` attempts an
/// operation), the server (keeping checksums, with `checksums`) and the
/// credentials file, every decision asked of `chooser`.
pub fn store(chooser: Chooser, attempts_max: u32, checksums: bool) -> (SimIo, S3, Server, FileId) {
    let mut io = SimIo::with_chooser(limits(BUF), 1, Faults::NONE, chooser);
    let cfg = server::ServerConfig::builder(Sock::new(0), CONNS, 1 + CONNS, CONNS, BUF, 2 << 40)
        .head_max(2048)
        .objects_max(4);
    // As S3 does: each part's CRC-64/NVME kept, and a completion's checked.
    let cfg = if checksums {
        cfg.checksum(|body: &[u8]| {
            longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(body))
        })
    } else {
        cfg
    };
    let mut server = Server::new(cfg.build().expect("server config"));
    let _: SocketAddr = server.start(&mut io, ADDR).expect("server starts");
    server.allow_access_keys(&[KEY_A]);
    let creds = io
        .register_file("/etc/store/credentials")
        .expect("credentials file");
    let http = client::ClientConfig::builder(CONNS, 1, 0, BUF, 1 << 40)
        .head_max(2048)
        .max_age_ns(60_000 * MS)
        .max_requests(1000)
        .request_timeout_ns(1_000 * MS)
        .zero_copy_min(4096)
        .build()
        .expect("client config");
    let file = CredentialsFile::new(
        creds,
        CREDS_BUF,
        REREAD_MS * MS,
        CREDS_TOKEN,
        Validate::List(longshore_s3::s3::KeyPrefix::EMPTY),
    );
    let mut s3 = S3::new(
        Config::new(
            longshore_s3::s3::Vendor::S3,
            "bucket.objects.test".into(),
            "us-test-1".into(),
            Credentials::new(KEY_A, &format!("secret-for-{KEY_A}")).expect("credentials"),
            http,
            Endpoint::Fixed(ADDR),
        )
        .with_bucket_in_path(None)
        .with_port(80)
        .with_credentials_file(Some(file))
        .with_requests_max(4)
        .with_attempts_max(attempts_max)
        .with_backoff_ns(50 * MS)
        .with_backoff_max_ns(400 * MS)
        .with_require_checksums(false),
    );
    s3.start(&mut io);
    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
        .expect("heartbeat");
    (io, s3, server, creds)
}

/// One tick of the backend, its completions handed to the store and the
/// server, the heartbeat kept going.
pub fn turn(
    io: &mut SimIo,
    s3: &mut S3,
    server: &mut Server,
    out: &mut Completions,
) -> Result<(), String> {
    io.tick(true, out).map_err(|e| format!("tick: {e:?}"))?;
    while let Some(c) = out.pop() {
        if c.token().get() == HEARTBEAT {
            s3.tick(io);
            io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                .map_err(|e| format!("heartbeat: {e:?}"))?;
        } else if !s3.on_completion(io, c) && !server.on_completion(io, c) {
            return Err(format!("unrouted completion {c:?}"));
        }
    }
    Ok(())
}
