// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! One shard built: its backend planned from the settings, its origins'
//! stores, its cache with its key table, modes and certificate, its
//! listeners and its disk tier. Initialization-time: it allocates and
//! may block.

use crate::program::{OriginPlan, Program};
use longshore_common::io::{Completions, Io, Limits, Sock};
use longshore_dns::Resolver;
use longshore_s3::creds::Credentials;
use longshore_s3::s3::{Config, Endpoint, Vendor, S3};
use longshore_s3::shards::Node;
use longshore_s3_cache::keys::{Keys, KeysConfig};
use longshore_s3_cache::membership::Membership;
use longshore_s3_cache::modes::Modes;
use longshore_s3_cache::settings::Settings;
use longshore_s3_cache::store::{DiskFiles, StoreEvent};
use longshore_s3_cache::{Cache, CacheConfig, Event, Origin, Stopper};
use std::net::SocketAddr;
use std::sync::Arc;

/// The cache's tokens, its key table's, and each origin's resolver's.
const CACHE_TOKENS: u64 = 1 << 40;
const KEYS_TOKENS: u64 = 2 << 40;
const RESOLVER_TOKENS: u64 = 3 << 40;
/// The program's own wait for a stop.
pub(crate) const WAKE_TOKEN: u64 = 1 << 50;
/// Its timer once stopping.
pub(crate) const TIMER_TOKEN: u64 = (1 << 50) + 1;

/// The bytes of a small buffer: a request head and the headers of an
/// object, and more than any answer's own lines.
const SMALL: u32 = 16 * 1024;
/// The large class when TLS takes it and nothing set it.
const TLS_BUFFER: u32 = 64 * 1024;
/// The least a TLS record buffer may be.
const TLS_BUFFER_MIN: u32 = 33_324;

const SEC: u64 = 1_000_000_000;

/// What every shard of a node shares, read once at start.
#[non_exhaustive]
pub struct Shared {
    /// The program's lines.
    pub program: Program,
    /// The cache's settings.
    pub settings: Settings,
    /// The map of the cluster, as the node last learned it.
    pub membership: Arc<Membership>,
    /// The node itself, as it tells the cluster.
    pub own: Node,
    /// The keys the origins are asked with.
    pub credentials: Option<Credentials>,
    /// The key table clients are verified with, and the modes, read.
    pub keys_text: Option<Vec<u8>>,
    /// The modes of the cache's prefixes, read.
    pub modes_text: Option<Vec<u8>>,
    /// The certificate chain and key, DER.
    pub tls: Option<(Vec<Vec<u8>>, Vec<u8>)>,
    /// Who resolves the origins' names and the cluster's.
    pub nameservers: Vec<SocketAddr>,
    /// This boot of the machine, and this run of the program.
    pub boot: [u8; 16],
    /// This run, as the disk tier's log tells it from others.
    pub run: [u8; 16],
}

/// A shard, built and listening.
#[non_exhaustive]
pub struct Built<IO> {
    /// Its backend.
    pub io: IO,
    /// Its cache.
    pub cache: Cache,
    /// What stops it, from any thread.
    pub stopper: Stopper,
    /// Its disk tier is ready: a planned stop can save to it.
    pub disk: bool,
}

/// A backend the program can build.
pub trait Backend: Io + Sized {
    /// A backend of `limits`.
    fn build(limits: Limits) -> std::io::Result<Self>;
}

impl Backend for longshore_common::io::posix::PosixIo {
    fn build(limits: Limits) -> std::io::Result<Self> {
        Self::new(limits)
    }
}

#[cfg(target_os = "linux")]
impl Backend for longshore_common::io::uring::UringIo {
    fn build(limits: Limits) -> std::io::Result<Self> {
        Self::new(limits)
    }
}

/// Where each origin's share of the backend is, past the cache's.
struct Layout {
    /// The first of the origins' TLS buffers, two a connection.
    #[cfg_attr(
        not(feature = "tls-core"),
        expect(dead_code, reason = "no origin speaks TLS without it")
    )]
    tls_first: u32,
    /// The first of the resolvers' sockets and small buffers, two and
    /// three a resolver.
    socks: u32,
    smalls: u32,
}

/// Plan core `core`'s backend: the cache's share, its key table's, its
/// origins' TLS and resolvers, and the program's wait.
fn plan(shared: &Shared) -> Result<(Limits, CacheConfig, Option<KeysConfig>, Layout), String> {
    let (program, settings) = (&shared.program, &shared.settings);
    let sizes = settings
        .sizes()
        .with_token_base(CACHE_TOKENS)
        .with_shards(program.sharded());
    let base = Limits::BASE.with_small_buffer_size(SMALL);
    let tls_origins = program.origins.iter().filter(|o| o.tls).count() as u32;
    let base = if tls_origins > 0 {
        base.with_buffer_size(TLS_BUFFER)
    } else {
        base
    };
    let (limits, config) = CacheConfig::plan(settings.limits(base), sizes)
        .map_err(|e| format!("the cache's plan: {e:?}"))?;
    let each = u32::try_from(settings.value("origins.connections").unwrap_or(0)).unwrap_or(0);
    let tls_first = limits.buffers();
    let limits = limits.with_buffers(tls_first + 2 * each * tls_origins);
    if tls_origins > 0 && limits.buffer_size() < TLS_BUFFER_MIN {
        return Err(format!(
            "the large class, {} bytes, is short of TLS's",
            limits.buffer_size()
        ));
    }
    let (limits, keys) = match shared.keys_text {
        Some(_) => {
            let table = settings.keys_sizes().with_token_base(KEYS_TOKENS);
            let (planned, keys) = KeysConfig::plan(limits, table)
                .map_err(|e| format!("the key table's plan: {e:?}"))?;
            (planned, Some(keys))
        }
        None => (limits, None),
    };
    let resolved = program
        .origins
        .iter()
        .filter(|o| o.address.is_none())
        .count() as u32;
    let layout = Layout {
        tls_first,
        socks: limits.sockets_max(),
        smalls: limits.small_buffers(),
    };
    let limits = limits
        .with_sockets_max(layout.socks + 2 * resolved)
        .with_small_buffers(layout.smalls + 3 * resolved)
        // Each resolver's four; the wait and the timer; and the files of
        // the key table and the modes, read at start.
        .with_ops_max(limits.ops_max() + 4 * resolved + 2)
        .with_files_max(limits.files_max() + 2);
    Ok((limits, config, keys, layout))
}

/// Build core `core` of the node `shared` describes: its disk tier ready
/// (what a stop before saved is then on disk, and comes back to memory as
/// the shard serves), and listening.
pub fn build<B: Backend>(core: u16, shared: &Shared) -> Result<Built<B>, String> {
    let program = &shared.program;
    let (limits, config, keys, layout) = plan(shared)?;
    let mut io = B::build(limits).map_err(|e| format!("the backend: {e}"))?;
    // `cached.no_delay`, on unless set off: see the program's settings.
    io.no_delay(program.no_delay);
    let mut origins = Vec::with_capacity(program.origins.len());
    let mut resolved = 0;
    for (n, o) in program.origins.iter().enumerate() {
        let n = u16::try_from(n).map_err(|_| "too many origins".to_string())?;
        let endpoint = match o.address {
            Some(addr) => Endpoint::Fixed(addr),
            None => {
                resolved += 1;
                resolver(shared, o, (&limits, &layout), resolved - 1)?
            }
        };
        let mut s3 = S3::new(origin_config(
            shared,
            (&limits, &config),
            (n, o),
            endpoint,
            &layout,
        )?);
        s3.start(&mut io);
        origins.push(Origin::new(&o.bucket, s3));
    }
    let cache = Cache::new(config, &limits, origins).map_err(|e| format!("the cache: {e:?}"))?;
    let mut cache = match (keys, &shared.keys_text, &program.keys_file) {
        (Some(planned), Some(text), Some(path)) => {
            let file = io.register_file(path).map_err(|e| format!("{path}: {e}"))?;
            let mut table = Keys::new(planned, &limits, &program.region, file);
            table.load(text).map_err(|e| format!("{path}: {e:?}"))?;
            cache.with_keys(table)
        }
        _ => cache.trusting(),
    };
    if let Some(text) = &shared.modes_text {
        let mut modes = Modes::new(shared.settings.modes_sizes());
        modes.load(text).map_err(|e| format!("the modes: {e:?}"))?;
        cache = cache.with_modes(modes);
    }
    cache = secured(cache, shared)?;
    let stopper = Stopper::new(io.waker());
    let mut cache = cache.with_stopper(&stopper);
    let disk = open_disk(&mut io, &mut cache, core, shared)?;
    listen(&mut io, &mut cache, core, shared)?;
    Ok(Built {
        io,
        cache,
        stopper,
        disk,
    })
}

/// The cache serving TLS, if the node has a certificate.
#[cfg(feature = "tls-core")]
fn secured(cache: Cache, shared: &Shared) -> Result<Cache, String> {
    let Some((chain, key)) = &shared.tls else {
        return Ok(cache);
    };
    let chain: Vec<&[u8]> = chain.iter().map(Vec::as_slice).collect();
    let setup = longshore_s3_cache::ServerSetup::new(&chain, key)
        .map_err(|e| format!("the certificate: {e:?}"))?;
    cache.with_tls(setup).map_err(|e| format!("TLS: {e:?}"))
}

#[cfg(not(feature = "tls-core"))]
fn secured(cache: Cache, shared: &Shared) -> Result<Cache, String> {
    match shared.tls {
        Some(_) => Err("a certificate, and a build without TLS".to_string()),
        None => Ok(cache),
    }
}

/// A resolver of origin `o`'s host, the `k`th of the shard's.
fn resolver(
    shared: &Shared,
    o: &OriginPlan,
    (limits, layout): (&Limits, &Layout),
    k: u32,
) -> Result<Endpoint, String> {
    if shared.nameservers.is_empty() {
        return Err(format!("no nameserver to resolve {} with", o.host_header()));
    }
    let (sock, small) = (layout.socks + 2 * k, layout.smalls + 3 * k);
    let config = longshore_dns::Config::new(
        shared.nameservers.clone(),
        vec![o.host_header()],
        [Sock::new(sock), Sock::new(sock + 1)],
        [limits.small(small), limits.small(small + 1)],
        limits.small(small + 2),
        RESOLVER_TOKENS + (u64::from(k) << 32),
    )
    .with_refresh_ns(30 * SEC)
    .with_timeout_ns(2 * SEC);
    let resolver = Resolver::new(config).map_err(|e| format!("{}: {e:?}", o.host_header()))?;
    Ok(Endpoint::Resolved(resolver))
}

/// Origin `n`'s store's configuration.
fn origin_config(
    shared: &Shared,
    (limits, config): (&Limits, &CacheConfig),
    (n, o): (u16, &OriginPlan),
    endpoint: Endpoint,
    layout: &Layout,
) -> Result<Config, String> {
    let credentials = shared
        .credentials
        .ok_or_else(|| "no credentials for the origins (AWS_ACCESS_KEY_ID)".to_string())?;
    let http = config
        .origin_client(limits, n)
        .ok_or_else(|| format!("origin {n} is not planned (origins.count)"))?
        .build()
        .map_err(|e| format!("origin {n}'s client: {e:?}"))?;
    let store = Config::new(
        Vendor::S3,
        o.host_header(),
        o.region.clone(),
        credentials,
        http,
        endpoint,
    )
    .with_port(o.port())
    .with_bucket_in_path(o.path_style.then(|| o.bucket.clone()))
    .with_requests_max(config.origin_requests())
    .with_attempts_max(2)
    .with_backoff_ns(SEC / 10)
    .with_backoff_max_ns(SEC);
    origin_tls(store, shared, (n, o), layout)
}

#[cfg(feature = "tls-core")]
fn origin_tls(
    store: Config,
    shared: &Shared,
    (n, o): (u16, &OriginPlan),
    layout: &Layout,
) -> Result<Config, String> {
    if !o.tls {
        return Ok(store);
    }
    let each =
        u32::try_from(shared.settings.value("origins.connections").unwrap_or(0)).unwrap_or(0);
    let before = shared.program.origins[..usize::from(n)]
        .iter()
        .filter(|p| p.tls)
        .count() as u32;
    let provider = longshore_tls::provider::Provider::preferred();
    let setup = longshore_tls::handshake::ClientSetup::with_public_roots_using(provider, false)
        .map_err(|e| format!("origin {n}'s TLS: {e:?}"))?;
    Ok(store.with_tls(Some((setup, layout.tls_first + 2 * each * before))))
}

#[cfg(not(feature = "tls-core"))]
fn origin_tls(
    store: Config,
    _: &Shared,
    (n, o): (u16, &OriginPlan),
    _: &Layout,
) -> Result<Config, String> {
    if o.tls {
        return Err(format!("origin {n} asks for TLS, and a build without it"));
    }
    Ok(store)
}

/// Listen as the node says: a shard at its own port, the shared one and
/// its Unix-domain socket; a node of one core alone at the shared port.
fn listen<IO: Io>(
    io: &mut IO,
    cache: &mut Cache,
    core: u16,
    shared: &Shared,
) -> Result<(), String> {
    let program = &shared.program;
    if !program.sharded() {
        let _: std::net::SocketAddr = cache
            .listen(io, program.listen)
            .map_err(|e| format!("{}: {e}", program.listen))?;
        return Ok(());
    }
    cache.join(shared.own, core, Arc::clone(&shared.membership));
    let own = program.own(core);
    let _: std::net::SocketAddr = cache.listen(io, own).map_err(|e| format!("{own}: {e}"))?;
    let _: std::net::SocketAddr = cache
        .listen_shared(io, program.listen)
        .map_err(|e| format!("{}: {e}", program.listen))?;
    if let Some(dir) = &program.unix_dir {
        cache.with_unix_dir(dir);
        let path = format!("{dir}/longshore-{core}.sock");
        // A socket a stop before left behind.
        if let Err(e) = std::fs::remove_file(&path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("{path}: {e}"));
            }
        }
        cache
            .listen_unix(io, &path)
            .map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(())
}

/// Open the disk tier, if the settings give it chunks: a file a drive,
/// each core its own, and its log on the first drive. Whether it is
/// ready, once it is or is off.
fn open_disk<IO: Io>(
    io: &mut IO,
    cache: &mut Cache,
    core: u16,
    shared: &Shared,
) -> Result<bool, String> {
    let settings = &shared.settings;
    if settings.value("store.disk_chunks").unwrap_or(0) == 0 {
        return Ok(false);
    }
    let drives = &shared.program.drives;
    let want = settings.value("store.drives").unwrap_or(1) as usize;
    if drives.len() != want {
        return Err(format!(
            "{} drives given, store.drives = {want}",
            drives.len()
        ));
    }
    let files: Vec<String> = drives
        .iter()
        .map(|d| format!("{d}/longshore-{core}.cache"))
        .collect();
    let names: Vec<&str> = files.iter().map(String::as_str).collect();
    let log = format!("{}/longshore-{core}.log", drives[0]);
    let mut disk = DiskFiles::new(&names);
    if settings.value("store.log").unwrap_or(0) != 0 {
        disk = disk.with_log(&log, shared.boot, shared.run);
    }
    cache
        .open_disk(io, &disk)
        .map_err(|e| format!("the disk tier: {e:?}"))?;
    let mut out = Completions::new(64);
    loop {
        while let Some(event) = cache.next_event() {
            match event {
                Event::Store(StoreEvent::DiskReady) => return Ok(true),
                Event::Store(StoreEvent::DiskOff { why } | StoreEvent::DiskReadOnly { why }) => {
                    eprintln!("longshore-cached: core {core}: the disk tier is off: {why:?}");
                    return Ok(false);
                }
                // Nothing else is told before it is ready.
                Event::Store(_) | _ => {}
            }
        }
        io.tick(true, &mut out)
            .map_err(|e| format!("the disk tier's backend: {e}"))?;
        while let Some(c) = out.pop() {
            let _: bool = cache.on_completion(io, c);
        }
        let now = io.now_ns();
        cache.poll(io, now);
    }
}
