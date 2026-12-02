// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! One ring for all of it: a cache, the files of a disk tier, the store of
//! an origin and the origin itself, planned onto one `Limits` and driven
//! by one loop, each taking only the completions of its own tokens.

use crate::peer::{End, Peer};
use crate::rig::{DENIED, GET};
use longshore_common::io::extents::Extents;
use longshore_common::io::{BufId, Completions, Io, Limits, Op, OpenFlags, Sock, Token};
use longshore_common::sim::{DiskConfig, Faults, SimIo};
use longshore_file::{Event, FileConfig, FileSizes, Files};
use longshore_http_client::client::ClientConfig;
use longshore_http_client::server::{Server, ServerConfig};
use longshore_s3::creds::Credentials;
use longshore_s3::s3::{Checksum, Config, Endpoint, Outcome, Vendor, S3};
use longshore_s3_cache::store::{StoreSizes, BLOCK_MIN};
use longshore_s3_cache::{Cache, CacheConfig, CacheSizes};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

const MS: u64 = 1_000_000;
const BUF: u32 = 16 << 10;
const SMALL: u32 = 8192;
const ORIGIN: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 80)), 80);
const CACHE: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 9)), 9000);
/// The origin's and the store's connections.
const CONNS: u32 = 2;
// Sockets: the origin's listener and connections, the store's, the client's.
const STORE_SOCK: u32 = 1 + CONNS;
const CLIENT_SOCK: u32 = 1 + 2 * CONNS;
// Large buffers: the origin's two a connection, the body stored, the client's two.
const BODY: BufId = BufId::new(2 * CONNS);
const CLIENT_BUFS: (BufId, BufId) = (BufId::new(2 * CONNS + 1), BufId::new(2 * CONNS + 2));
// Tokens, a range each.
const CLIENT_AT: u64 = 1 << 40;
const ORIGIN_AT: u64 = 2 << 40;
const STORE_AT: u64 = 3 << 40;
const FILES_AT: u64 = 4 << 40;
const CACHE_AT: u64 = 5 << 40;
const HEARTBEAT: u64 = 1 << 50;

/// What the backend has before the sets are planned onto it: what the
/// origin, the store and the client take, which are numbered by hand.
fn base() -> Limits {
    Limits::BASE
        .with_sockets_max(2 + 2 * CONNS)
        .with_buffers(2 * CONNS + 3)
        .with_buffer_size(BUF)
        // The store's request heads.
        .with_small_buffers(CONNS)
        .with_small_buffer_size(SMALL)
        // The files' own two: of the size of the cache's chunks, as the
        // class has one size.
        .with_aligned_buffers(2)
        .with_aligned_buffer_size(BLOCK_MIN)
        .with_block_size(4096)
        .with_ops_max(32)
}

fn store(limits: &Limits) -> S3 {
    let http = ClientConfig::builder(CONNS, STORE_SOCK, limits.small(0).get(), BUF, STORE_AT)
        .head_max(SMALL)
        .max_age_ns(60_000 * MS)
        .max_requests(1000)
        .request_timeout_ns(1_000 * MS)
        .zero_copy_min(4096)
        .tls_batch(256 * 1024)
        .build()
        .unwrap();
    let credentials = Credentials::new("AKIDEXAMPLE", "secret").unwrap();
    let host = "bucket.objects.test".into();
    let config = Config::new(
        Vendor::S3,
        host,
        "us-test-1".into(),
        credentials,
        http,
        Endpoint::Fixed(ORIGIN),
    );
    S3::new(
        config
            .with_bucket_in_path(None)
            .with_port(80)
            .with_credentials_file(None)
            .with_requests_max(2)
            .with_attempts_max(2)
            .with_backoff_ns(100 * MS)
            .with_backoff_max_ns(800 * MS)
            .with_require_checksums(false),
    )
}

/// Everything on the one backend.
struct Shared {
    io: SimIo,
    origin: Server,
    s3: S3,
    files: Files,
    x: Extents,
    cache: Cache,
    client: Peer,
}

fn shared() -> Shared {
    let file_sizes = FileSizes::new(2, 2).with_token_base(FILES_AT);
    let (limits, file_config) = FileConfig::plan(base(), file_sizes).unwrap();
    let tiers = StoreSizes::new(2, 4).with_block(BLOCK_MIN);
    let cache_sizes = CacheSizes::new(2, tiers).with_token_base(CACHE_AT);
    let (limits, cache_config) = CacheConfig::plan(limits, cache_sizes).unwrap();
    let mut io = SimIo::new(limits, 3, Faults::NONE);
    io.setup_disk(
        DiskConfig::BASE
            .with_max_files(4)
            .with_max_dirs(2)
            .with_max_bytes_per_file(1 << 20)
            .with_max_name_len(64)
            .with_sector_size(4096),
    );
    let origin_config = ServerConfig::builder(Sock::new(0), CONNS, 1, 0, BUF, ORIGIN_AT)
        .head_max(SMALL)
        .objects_max(4)
        .build()
        .unwrap();
    let mut origin = Server::new(origin_config);
    assert_eq!(origin.start(&mut io, ORIGIN).unwrap(), ORIGIN);
    let mut s3 = store(&limits);
    s3.start(&mut io);
    let mut cache = Cache::new(cache_config, &limits, Vec::new()).unwrap();
    assert_eq!(cache.listen(&mut io, CACHE).unwrap(), CACHE);
    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
        .unwrap();
    Shared {
        io,
        origin,
        s3,
        files: Files::new(file_config, &limits),
        x: Extents::new(limits.aligned(0), 2),
        cache,
        client: Peer::new(Sock::new(CLIENT_SOCK), CLIENT_BUFS, CLIENT_AT),
    }
}

impl Shared {
    /// Hand `c` to whoever takes it: which of the five, by its range of
    /// tokens, and nobody else.
    fn route(&mut self, c: longshore_common::io::Completion) -> usize {
        let Shared {
            io,
            origin,
            s3,
            files,
            x,
            cache,
            client,
        } = self;
        let by = [
            client.on_completion(io, c),
            origin.on_completion(io, c),
            s3.on_completion(io, c),
            files.on_completion(io, x, c),
            cache.on_completion(io, c),
        ];
        let range = (c.token().get() >> 40) as usize - 1;
        let takers: Vec<usize> = (0..5).filter(|k| by[*k]).collect();
        assert_eq!(takers, [range], "token {:#x}", c.token().get());
        range
    }
}

#[test]
fn a_cache_its_files_its_store_and_an_origin_share_one_backend() {
    let mut w = shared();
    // One piece of work for each, all in flight at once.
    w.io.buf(BODY)[..300].fill(0x5a);
    w.s3.store(&mut w.io, 7, "kept", BODY, 300, Checksum::None)
        .unwrap();
    let flags = OpenFlags::NONE.with_write(true).with_create(true);
    let opened = w.files.open(&mut w.io, "tier.cache", flags).unwrap();
    w.client.start(&mut w.io, CACHE, GET, DENIED.len() as u32);

    let mut out = Completions::new(64);
    let (mut stored, mut file_done) = (None, None);
    // How many completions each took.
    let mut taken = [0u32; 5];
    for _ in 0..2_000 {
        if stored.is_some() && file_done.is_some() && w.client.done() {
            break;
        }
        w.io.tick(true, &mut out).unwrap();
        while let Some(c) = out.pop() {
            if c.token().get() == HEARTBEAT {
                w.s3.tick(&mut w.io);
                w.io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                    .unwrap();
            } else {
                taken[w.route(c)] += 1;
            }
        }
        let now = w.io.now_ns();
        w.cache.poll(&mut w.io, now);
        w.files.poll(&mut w.io, &mut w.x);
        assert_eq!(w.cache.audit(), Ok(()));
        while let Some(done) = w.s3.poll() {
            stored = Some((done.token(), done.outcome()));
        }
        while let Some(Event::Done { ticket, result, .. }) = w.files.next_event() {
            file_done = Some((ticket, result));
        }
    }
    assert_eq!(stored, Some((7, Outcome::Stored)));
    assert_eq!(file_done, Some((opened, Ok(0))));
    assert_eq!(w.client.end, Some(End::Whole));
    assert_eq!(w.client.received(&mut w.io), DENIED.as_bytes());
    assert_eq!(w.origin.object("/kept").map(<[u8]>::len), Some(300));
    assert!(
        taken.iter().all(|n| *n > 0),
        "each had completions: {taken:?}"
    );
    assert_eq!(w.cache.counts().stray(), 0);
}
