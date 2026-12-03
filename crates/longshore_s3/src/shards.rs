// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The shards of a cache cluster, and which owns a key.
//!
//! A shard is a core of a node. Each object, named by its bucket and key,
//! has one owner, found by rendezvous hashing in two steps: the node whose
//! score for the object is highest, then the core of that node whose score
//! is highest. A node is known by its name, not its address, so that a
//! node started again elsewhere (a pod of a StatefulSet, say) owns what it
//! owned before. Adding or removing a node moves only the objects it owns
//! or comes to own; the rest keep their owner.
//!
//! The hash is FNV-1a over the bytes, finished with SplitMix64: written
//! out here, so that every node and every client computes the same owner
//! whatever it was built with. A node that says it is leaving owns
//! nothing.
//!
//! A map is told as text, one line a node, after a line with its version:
//!
//! ```text
//! shards 1 <version>
//! node <name> <address or -> <leaving: 0 or 1> <port>,<port>,...
//! ```
//!
//! A node telling its own shards gives `-` for its address: the asker
//! knows the address it asked.

use std::net::IpAddr;

/// The most nodes of a map.
pub const NODES_MOST: usize = 64;
/// The most cores of a node.
pub const CORES_MOST: usize = 64;
/// The longest name of a node.
pub const NAME_MOST: usize = 63;
/// The most bytes a map is told in: a line a node and the version's.
pub const TEXT_MOST: usize = 32 + NODES_MOST * (5 + NAME_MOST + 1 + 39 + 3 + CORES_MOST * 6 + 1);

/// A node of a cache cluster: its name, its address, its cores' ports,
/// and whether it is leaving.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Node {
    name: [u8; NAME_MOST],
    name_len: u8,
    addr: Option<IpAddr>,
    ports: [u16; CORES_MOST],
    cores: u8,
    leaving: bool,
}

impl Node {
    /// A node named `name`, at `addr` if it is known, whose cores listen
    /// on `ports`, the first core's first. `None` if the name is empty,
    /// longer than [`NAME_MOST`] or holds a byte that is not visible
    /// ASCII, or there are no ports or more than [`CORES_MOST`].
    #[must_use]
    pub fn new(name: &[u8], addr: Option<IpAddr>, ports: &[u16]) -> Option<Node> {
        let visible = name.iter().all(|b| b.is_ascii_graphic());
        if name.is_empty() || name.len() > NAME_MOST || !visible {
            return None;
        }
        if ports.is_empty() || ports.len() > CORES_MOST {
            return None;
        }
        let mut node = Node {
            name: [0; NAME_MOST],
            name_len: name.len() as u8,
            addr,
            ports: [0; CORES_MOST],
            cores: ports.len() as u8,
            leaving: false,
        };
        node.name[..name.len()].copy_from_slice(name);
        node.ports[..ports.len()].copy_from_slice(ports);
        Some(node)
    }

    /// The node as one that is leaving, or not.
    #[must_use]
    pub const fn leaving(mut self, leaving: bool) -> Node {
        self.leaving = leaving;
        self
    }

    /// The node at `addr`.
    #[must_use]
    pub const fn at(mut self, addr: IpAddr) -> Node {
        self.addr = Some(addr);
        self
    }

    /// Its name.
    #[must_use]
    pub fn name(&self) -> &[u8] {
        &self.name[..usize::from(self.name_len)]
    }

    /// Its address, if it is known.
    #[must_use]
    pub const fn addr(&self) -> Option<IpAddr> {
        self.addr
    }

    /// Its cores' ports, the first core's first.
    #[must_use]
    pub fn ports(&self) -> &[u16] {
        &self.ports[..usize::from(self.cores)]
    }

    /// Whether it is leaving: it owns nothing.
    #[must_use]
    pub const fn is_leaving(&self) -> bool {
        self.leaving
    }
}

/// The shard that owns an object: a node of the map, by its place, and
/// a core of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[non_exhaustive]
pub struct Owner {
    /// The node's place in the map.
    pub node: usize,
    /// The core of the node.
    pub core: u16,
}

/// The shards of a cache cluster: its nodes, in no order that matters,
/// and the map's version.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Shards {
    nodes: [Option<Node>; NODES_MOST],
    count: usize,
}

impl Default for Shards {
    fn default() -> Shards {
        Shards::new()
    }
}

impl Shards {
    /// A map of no node: it owns nothing.
    #[must_use]
    pub const fn new() -> Shards {
        Shards {
            nodes: [None; NODES_MOST],
            count: 0,
        }
    }

    /// The map with `node` in it, in place of one of the same name.
    /// `None` if the map holds [`NODES_MOST`] nodes already.
    #[must_use]
    pub fn with(mut self, node: Node) -> Option<Shards> {
        let same = self.nodes().position(|n| n.name() == node.name());
        match same {
            Some(at) => self.nodes[at] = Some(node),
            None if self.count < NODES_MOST => {
                self.nodes[self.count] = Some(node);
                self.count += 1;
            }
            None => return None,
        }
        Some(self)
    }

    /// Its nodes.
    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.nodes[..self.count].iter().flatten()
    }

    /// The node at place `at`.
    #[must_use]
    pub fn node(&self, at: usize) -> Option<&Node> {
        self.nodes.get(at).and_then(Option::as_ref)
    }

    /// How many nodes it has.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.count
    }

    /// Whether it has none.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Its version: the same for two maps of the same nodes, whatever
    /// their order, and another for any other.
    #[must_use]
    pub fn version(&self) -> u64 {
        // Each node's hash, summed: the order of the nodes does not count.
        self.nodes().fold(0u64, |sum, n| {
            let mut h = fnv(FNV_BASIS, n.name());
            h = fnv(h, &[u8::from(n.leaving), n.cores]);
            for port in n.ports() {
                h = fnv(h, &port.to_le_bytes());
            }
            if let Some(addr) = n.addr {
                h = match addr {
                    IpAddr::V4(a) => fnv(h, &a.octets()),
                    IpAddr::V6(a) => fnv(h, &a.octets()),
                };
            }
            sum.wrapping_add(mix(h))
        })
    }

    /// The shard that owns the object `key` of `bucket`: `None` if no node
    /// but those leaving is in the map.
    #[must_use]
    pub fn owner(&self, bucket: &[u8], key: &[u8]) -> Option<Owner> {
        let object = object_hash(bucket, key);
        let mut best: Option<(u64, usize)> = None;
        for (at, node) in self.nodes[..self.count].iter().enumerate() {
            let Some(node) = node.filter(|n| !n.leaving) else {
                continue;
            };
            let score = mix(object ^ fnv(FNV_BASIS, node.name()));
            // A tie, as unlikely as it is, goes to the lesser name.
            let better = best.is_none_or(|(top, other)| {
                let named = |p: usize| self.nodes[p].map(|n| n.name);
                score > top || (score == top && named(at) < named(other))
            });
            if better {
                best = Some((score, at));
            }
        }
        let (_, at) = best?;
        let node = self.nodes[at]?;
        let named = fnv(FNV_BASIS, node.name());
        let core = (0..u16::from(node.cores))
            .max_by_key(|core| (mix(object ^ mix(named ^ u64::from(*core))), u16::MAX - core))?;
        Some(Owner { node: at, core })
    }

    /// The map told as text into `out`, its version first: its length, or
    /// `None` if it does not fit. With `own`, the nodes' addresses as `-`.
    #[must_use]
    pub fn write(&self, out: &mut [u8], own: bool) -> Option<usize> {
        let mut w = Writer { out, at: 0 };
        w.put(b"shards 1 ")?;
        w.decimal(self.version())?;
        w.put(b"\n")?;
        for node in self.nodes() {
            w.put(b"node ")?;
            w.put(node.name())?;
            w.put(b" ")?;
            match node.addr.filter(|_| !own) {
                Some(addr) => {
                    let mut text = [0u8; 48];
                    let len = ip_text(addr, &mut text);
                    w.put(&text[..len])?;
                }
                None => w.put(b"-")?,
            }
            w.put(if node.leaving { b" 1 " } else { b" 0 " })?;
            for (k, port) in node.ports().iter().enumerate() {
                if k > 0 {
                    w.put(b",")?;
                }
                w.decimal(u64::from(*port))?;
            }
            w.put(b"\n")?;
        }
        Some(w.at)
    }

    /// The map told in `text`, each node without an address given `at`:
    /// `None` if it is not one. The version told is not taken: a map's is
    /// what its nodes make it.
    #[must_use]
    pub fn read(text: &[u8], at: Option<IpAddr>) -> Option<Shards> {
        let text = core::str::from_utf8(text).ok()?;
        let mut lines = text.lines();
        let mut first = lines.next()?.split(' ');
        if (first.next()?, first.next()?) != ("shards", "1") {
            return None;
        }
        let _: u64 = first.next()?.parse().ok()?;
        let mut shards = Shards::new();
        for line in lines.filter(|l| !l.is_empty()) {
            let mut word = line.split(' ');
            if word.next()? != "node" {
                return None;
            }
            let name = word.next()?;
            let addr = match word.next()? {
                "-" => at,
                told => Some(told.parse().ok()?),
            };
            let leaving = match word.next()? {
                "0" => false,
                "1" => true,
                _ => return None,
            };
            let mut ports = [0u16; CORES_MOST];
            let mut cores = 0;
            for port in word.next()?.split(',') {
                *ports.get_mut(cores)? = port.parse().ok()?;
                cores += 1;
            }
            if word.next().is_some() {
                return None;
            }
            let node = Node::new(name.as_bytes(), addr, &ports[..cores])?.leaving(leaving);
            shards = shards.with(node)?;
        }
        Some(shards)
    }
}

const FNV_BASIS: u64 = 0xCBF2_9CE4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01B3;

/// FNV-1a of `bytes`, from `h`.
/// The host a node's connections are kept apart as in an HTTP client's
/// pool, from 1 (0 is a store's own endpoint): a hash of the address and
/// port, the same in every run. A pool reuses an idle connection by its
/// host, whatever address a request names, so each node needs one of its
/// own: two nodes that share one, as unlikely as it is, reach each other's
/// node, which relays what is not its own.
#[must_use]
pub fn host_id(addr: std::net::SocketAddr) -> u16 {
    let ip = match addr.ip() {
        IpAddr::V4(ip) => ip.to_ipv6_mapped().octets(),
        IpAddr::V6(ip) => ip.octets(),
    };
    let h = fnv(fnv(FNV_BASIS, &ip), &addr.port().to_le_bytes());
    (h % u64::from(u16::MAX)) as u16 + 1
}

fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

/// SplitMix64's finaliser.
const fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The hash of the object `key` of `bucket`: the two told apart by a
/// byte neither holds where they meet.
fn object_hash(bucket: &[u8], key: &[u8]) -> u64 {
    mix(fnv(fnv(fnv(FNV_BASIS, bucket), b"/"), key))
}

/// `addr` as text into `out`: its length.
fn ip_text(addr: IpAddr, out: &mut [u8; 48]) -> usize {
    use std::io::Write;
    let mut cursor = std::io::Cursor::new(&mut out[..]);
    // 48 bytes hold any address as text.
    match write!(cursor, "{addr}") {
        Ok(()) => cursor.position() as usize,
        Err(_) => 0,
    }
}

/// Bytes put one after the other into a buffer that may be too short.
struct Writer<'a> {
    out: &'a mut [u8],
    at: usize,
}

impl Writer<'_> {
    fn put(&mut self, bytes: &[u8]) -> Option<()> {
        self.out
            .get_mut(self.at..self.at + bytes.len())?
            .copy_from_slice(bytes);
        self.at += bytes.len();
        Some(())
    }

    fn decimal(&mut self, mut n: u64) -> Option<()> {
        let mut digits = [0u8; 20];
        let mut at = digits.len();
        loop {
            at -= 1;
            digits[at] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        self.put(&digits[at..])
    }
}

#[cfg(test)]
#[path = "shards_tests.rs"]
mod tests;
