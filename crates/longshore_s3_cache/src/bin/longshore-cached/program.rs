// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the program is told: its own lines, `cached.<name> = <value>`, in
//! the same file as the cache's settings (`longshore_s3_cache::settings`),
//! which take every other line.
//!
//! ```text
//! cached.name = cache-0            # the node, as the cluster knows it
//! cached.cores = 4                 # one shard a core
//! cached.pin = 0                   # pin core k's thread to CPU 0 + k
//! cached.listen = 0.0.0.0:9000     # the port the node's cores share
//! cached.port = 9100               # core k's own port is 9100 + k
//! cached.unix_dir = /run/longshore # each core's Unix-domain socket
//! cached.nodes = 10.0.0.5:9000, 10.0.0.6:9000
//! cached.origin.0.bucket = data
//! cached.origin.0.host = s3.us-east-1.amazonaws.com
//! cached.origin.0.region = us-east-1
//! cached.drives = /mnt/nvme0, /mnt/nvme1
//! cached.no_delay = true           # TCP_NODELAY, on by default
//! ```
//!
//! `cached.no_delay` sets `TCP_NODELAY` on every connection a core
//! accepts or opens to an origin. On, an answer's head and a small body
//! leave as soon as they are written. Off, Nagle's algorithm holds a small
//! segment back until the one before it is acknowledged, and a client that
//! delays its acknowledgments (Linux does, by up to 40 ms) waits that long
//! for every small answer: on 8 connections, 4 KiB hits from memory ran at
//! about 125 a second with it off and 23,000 with it on, one core between
//! two DGX Sparks.
//! Large bodies are not affected. Turn it off only where the number of
//! packets costs more than the latency of small answers.
//!
//! Blank lines and what follows a `#` are skipped. An unknown `cached.`
//! name, a value out of form or a name given twice is refused, naming the
//! line. The cache's settings read the rest, the program's lines blanked
//! so that a refusal there names the right line too. `origins.count` is
//! the number of origins given, unless the settings say it themselves.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// The prefix of the program's own lines.
pub const PREFIX: &str = "cached.";

/// Where a node finds the other nodes of its cluster.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Members {
    /// None: the node is the whole cluster.
    Alone,
    /// These, each a node's shared port.
    Nodes(Vec<SocketAddr>),
    /// The addresses this name resolves to, each on `port`, asked of
    /// `servers` (those of `/etc/resolv.conf` if none is given).
    Name {
        /// The name.
        host: String,
        /// The shared port of each node.
        port: u16,
        /// The nameservers asked.
        servers: Vec<SocketAddr>,
    },
}

/// An origin: a bucket of a store the cache stands in front of.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OriginPlan {
    /// The bucket, as clients name it and as the store knows it.
    pub bucket: String,
    /// The store's host: `<bucket>.<host>` is asked unless `path_style`.
    pub host: String,
    /// The store's region, requests are signed for.
    pub region: String,
    /// Its port; 443 over TLS, 80 without.
    pub port: Option<u16>,
    /// The store is asked over TLS.
    pub tls: bool,
    /// The bucket in the path (`/<bucket>/<key>`), not in the host.
    pub path_style: bool,
    /// Its address, if it is not to be resolved.
    pub address: Option<SocketAddr>,
}

impl OriginPlan {
    /// The host its requests name.
    #[must_use]
    pub fn host_header(&self) -> String {
        if self.path_style {
            self.host.clone()
        } else {
            format!("{}.{}", self.bucket, self.host)
        }
    }

    /// The port it is asked on.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(if self.tls { 443 } else { 80 })
    }
}

/// The program's own configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Program {
    /// The node's name, as the cluster knows it.
    pub name: String,
    /// Shards: one thread, one backend and one cache a core.
    pub cores: u16,
    /// The CPU core 0's thread is pinned to, core k's to that plus k.
    pub pin: Option<usize>,
    /// The port the node's cores share.
    pub listen: SocketAddr,
    /// Core 0's own port; core k's is this plus k.
    pub port: u16,
    /// The address each core's own port is bound at.
    pub bind: IpAddr,
    /// Where each core's Unix-domain socket is, `longshore-<core>.sock`.
    pub unix_dir: Option<String>,
    /// `epoll` on Linux rather than `io_uring`.
    pub portable: bool,
    /// `TCP_NODELAY` on every connection.
    pub no_delay: bool,
    /// How long a stop may take, the memory tier's save among it.
    pub stop_ns: u64,
    /// How long a node told to stop stays, announced as leaving, before
    /// it stops: long enough for the other nodes to learn it.
    pub leave_ns: u64,
    /// Where the other nodes are found.
    pub members: Members,
    /// How often the other nodes are asked for their shards, and how
    /// long a round may take.
    pub every_ns: u64,
    /// How long a round of asking may take.
    pub round_ns: u64,
    /// The region clients sign their requests for.
    pub region: String,
    /// The key table clients' requests are verified with; with none,
    /// every request is trusted.
    pub keys_file: Option<String>,
    /// The modes of the cache's prefixes; with none, every key is kept
    /// under `immutable`.
    pub modes_file: Option<String>,
    /// The certificate chain and key the cache serves TLS with, PEM.
    pub tls_cert: Option<String>,
    /// Its key, PEM.
    pub tls_key: Option<String>,
    /// A directory on each drive of the disk tier.
    pub drives: Vec<String>,
    /// The buckets the cache stands in front of.
    pub origins: Vec<OriginPlan>,
}

impl Default for Program {
    fn default() -> Program {
        Program {
            name: "node".to_string(),
            cores: 1,
            pin: None,
            listen: SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 9000),
            port: 9100,
            bind: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            unix_dir: None,
            portable: false,
            no_delay: true,
            stop_ns: 20 * SEC,
            leave_ns: 0,
            members: Members::Alone,
            every_ns: 5 * SEC,
            round_ns: SEC,
            region: "us-east-1".to_string(),
            keys_file: None,
            modes_file: None,
            tls_cert: None,
            tls_key: None,
            drives: Vec::new(),
            origins: Vec::new(),
        }
    }
}

const SEC: u64 = 1_000_000_000;

/// Why a configuration is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProgramError {
    /// The line, from 1; 0 for the file as a whole.
    pub line: usize,
    /// What is wrong.
    pub what: String,
}

impl fmt::Display for ProgramError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(f, "{}", self.what)
        } else {
            write!(f, "line {}: {}", self.line, self.what)
        }
    }
}

impl std::error::Error for ProgramError {}

impl Program {
    /// The program's lines of `text`, and `text` with them blanked, for
    /// the cache's settings to read.
    pub fn read(text: &[u8]) -> Result<(Program, Vec<u8>), ProgramError> {
        let mut reading = Reading::default();
        let mut rest = Vec::with_capacity(text.len());
        let mut given: Vec<String> = Vec::new();
        for (n, raw) in text.split(|b| *b == b'\n').enumerate() {
            let line = n + 1;
            let content = raw.split(|b| *b == b'#').next().unwrap_or(raw);
            let content = String::from_utf8_lossy(content);
            let trimmed = content.trim();
            if !trimmed.starts_with(PREFIX) {
                rest.extend_from_slice(raw);
                rest.push(b'\n');
                continue;
            }
            rest.push(b'\n');
            let fail = |what: String| ProgramError { line, what };
            let (name, value) = trimmed
                .split_once('=')
                .map(|(k, v)| (k.trim(), v.trim()))
                .ok_or_else(|| fail("not `name = value`".to_string()))?;
            if given.iter().any(|g| g == name) {
                return Err(fail(format!("`{name}` given twice")));
            }
            given.push(name.to_string());
            match reading.set(&name[PREFIX.len()..], value) {
                Ok(()) => {}
                Err(None) => return Err(fail(format!("unknown setting `{name}`"))),
                Err(Some(what)) => return Err(fail(format!("`{name}`: {what}: `{value}`"))),
            }
        }
        Ok((reading.whole()?, rest))
    }

    /// Whether the cache is a shard: of a cluster, or of a node of more
    /// than one core.
    #[must_use]
    pub fn sharded(&self) -> bool {
        self.cores > 1 || self.members != Members::Alone
    }

    /// Core `core`'s own address.
    #[must_use]
    pub fn own(&self, core: u16) -> SocketAddr {
        SocketAddr::new(self.bind, self.port + core)
    }

    /// The ports of the node's cores, the first core's first.
    #[must_use]
    pub fn ports(&self) -> Vec<u16> {
        (0..self.cores).map(|k| self.port + k).collect()
    }
}

fn whole(what: &str) -> ProgramError {
    ProgramError {
        line: 0,
        what: what.to_string(),
    }
}

/// An origin as its lines give it so far.
#[derive(Default)]
struct Partial {
    bucket: Option<String>,
    host: Option<String>,
    region: Option<String>,
    port: Option<u16>,
    tls: Option<bool>,
    path_style: bool,
    address: Option<SocketAddr>,
}

impl Partial {
    fn whole(self, n: usize) -> Result<OriginPlan, ProgramError> {
        let need = |what: &str| whole(&format!("`cached.origin.{n}.{what}` missing"));
        let mut plan = OriginPlan {
            bucket: self.bucket.ok_or_else(|| need("bucket"))?,
            host: self.host.ok_or_else(|| need("host"))?,
            region: self.region.ok_or_else(|| need("region"))?,
            port: self.port,
            tls: self.tls.unwrap_or(true),
            path_style: self.path_style,
            address: self.address,
        };
        // A host that is an address is not a name to resolve: asked of a
        // nameserver, it may never come back as one.
        if plan.address.is_none() {
            if let Ok(ip) = plan.host.parse::<IpAddr>() {
                plan.address = Some(SocketAddr::new(ip, plan.port()));
            }
        }
        Ok(plan)
    }
}

/// A program as its lines give it so far.
#[derive(Default)]
struct Reading {
    program: Program,
    /// The cluster's name, its port and its nameservers.
    name: Option<String>,
    name_port: Option<u16>,
    servers: Vec<SocketAddr>,
    leave: Option<u64>,
    origins: Vec<Partial>,
}

impl Reading {
    /// Take `cached.<key> = value`: `Err(None)` for no such setting,
    /// `Err(Some(what))` for a value out of form.
    fn set(&mut self, key: &str, value: &str) -> Result<(), Option<&'static str>> {
        let p = &mut self.program;
        let text = || {
            (!value.is_empty())
                .then(|| value.to_string())
                .ok_or(Some("a value"))
        };
        let time = || duration(value).ok_or(Some("a duration"));
        let some = |what: &'static str| Some(what);
        match key {
            "name" => p.name = text()?,
            "cores" => {
                p.cores = value
                    .parse()
                    .ok()
                    .filter(|c| (1..=64).contains(c))
                    .ok_or(some("1 to 64 cores"))?;
            }
            "pin" if value == "none" => p.pin = None,
            "pin" => p.pin = Some(value.parse().map_err(|_| some("a CPU or `none`"))?),
            "listen" => p.listen = value.parse().map_err(|_| some("an address"))?,
            "port" => p.port = value.parse().map_err(|_| some("a port"))?,
            "bind" => p.bind = value.parse().map_err(|_| some("an address"))?,
            "unix_dir" => p.unix_dir = Some(text()?),
            "portable" => p.portable = flag(value).ok_or(some("a flag"))?,
            "no_delay" => p.no_delay = flag(value).ok_or(some("a flag"))?,
            "stop_timeout" => p.stop_ns = time()?,
            "leave_wait" => self.leave = Some(time()?),
            "nodes" => {
                let nodes = list(value, |v| v.parse().ok()).ok_or(some("addresses"))?;
                p.members = Members::Nodes(nodes);
            }
            "cluster_name" => self.name = Some(text()?),
            "cluster_port" => self.name_port = Some(value.parse().map_err(|_| some("a port"))?),
            "nameservers" => self.servers = list(value, nameserver).ok_or(some("addresses"))?,
            "cluster_every" => p.every_ns = time()?.max(1),
            "cluster_round" => p.round_ns = time()?.max(1),
            "region" => p.region = text()?,
            "keys_file" => p.keys_file = Some(text()?),
            "modes_file" => p.modes_file = Some(text()?),
            "tls_cert" => p.tls_cert = Some(text()?),
            "tls_key" => p.tls_key = Some(text()?),
            "drives" => {
                p.drives = list(value, |v| Some(v.to_string())).ok_or(some("directories"))?
            }
            _ if key.starts_with("origin.") => {
                origin_line(&mut self.origins, key, value).map_err(Some)?
            }
            _ => return Err(None),
        }
        Ok(())
    }

    /// The program the lines gave, checked whole.
    fn whole(self) -> Result<Program, ProgramError> {
        let mut program = self.program;
        if let Some(host) = self.name {
            if program.members != Members::Alone {
                return Err(whole("`cached.nodes` and `cached.cluster_name` both given"));
            }
            let port = self.name_port.unwrap_or(program.listen.port());
            program.members = Members::Name {
                host,
                port,
                servers: self.servers,
            };
        }
        // Long enough for every other node to have asked once; each may
        // be as long as a duration can be.
        program.leave_ns = match (self.leave, &program.members) {
            (Some(ns), _) => ns,
            (None, Members::Alone) => 0,
            (None, _) => program.every_ns.saturating_add(program.round_ns),
        };
        program.origins = self
            .origins
            .into_iter()
            .enumerate()
            .map(|(n, o)| o.whole(n))
            .collect::<Result<_, _>>()?;
        if program.tls_cert.is_some() != program.tls_key.is_some() {
            return Err(whole("`cached.tls_cert` and `cached.tls_key` go together"));
        }
        let last = u32::from(program.port) + u32::from(program.cores) - 1;
        if last > u32::from(u16::MAX) {
            return Err(whole("`cached.port` leaves no port for the last core"));
        }
        Ok(program)
    }
}

/// `cached.origin.<n>.<what> = value`: origins are numbered from 0, in
/// order.
fn origin_line(origins: &mut Vec<Partial>, key: &str, value: &str) -> Result<(), &'static str> {
    let rest = &key["origin.".len()..];
    let (n, what) = rest.split_once('.').ok_or("`origin.<n>.<what>`")?;
    let n: usize = n.parse().map_err(|_| "origins numbered from 0")?;
    if n > origins.len() || n >= usize::from(u16::MAX) {
        return Err("origins numbered from 0, in order");
    }
    if n == origins.len() {
        origins.push(Partial::default());
    }
    let o = &mut origins[n];
    match what {
        "bucket" if !value.is_empty() => o.bucket = Some(value.to_string()),
        "host" if !value.is_empty() => o.host = Some(value.to_string()),
        "region" if !value.is_empty() => o.region = Some(value.to_string()),
        "port" => o.port = Some(value.parse().map_err(|_| "a port")?),
        "tls" => o.tls = Some(flag(value).ok_or("a flag")?),
        "path_style" => o.path_style = flag(value).ok_or("a flag")?,
        "address" => o.address = Some(value.parse().map_err(|_| "an address")?),
        _ => return Err("an origin's bucket, host, region, port, tls, path_style or address"),
    }
    Ok(())
}

/// `true` or `false`.
fn flag(value: &str) -> Option<bool> {
    match value {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// A whole number of `ms`, `s`, `m` or `h`, or `0`: nanoseconds.
pub fn duration(value: &str) -> Option<u64> {
    if value == "0" {
        return Some(0);
    }
    let at = value.find(|c: char| !c.is_ascii_digit())?;
    let (n, unit) = value.split_at(at);
    let n: u64 = n.parse().ok()?;
    let each: u64 = match unit.trim() {
        "ms" => 1_000_000,
        "s" => SEC,
        "m" => 60 * SEC,
        "h" => 3_600 * SEC,
        _ => return None,
    };
    n.checked_mul(each)
}

/// A list of values, `,` between them: `None` if one is not one.
fn list<T>(value: &str, one: impl Fn(&str) -> Option<T>) -> Option<Vec<T>> {
    value
        .split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(one)
        .collect()
}

/// A nameserver: an address, port 53 if none is given.
fn nameserver(value: &str) -> Option<SocketAddr> {
    value.parse().ok().or_else(|| {
        value
            .parse::<IpAddr>()
            .ok()
            .map(|ip| SocketAddr::new(ip, 53))
    })
}

#[cfg(test)]
#[path = "program_tests.rs"]
mod tests;
