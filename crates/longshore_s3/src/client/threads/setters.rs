// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The [`Builder`]'s setters. Each records one setting and returns the
//! builder, so they chain; [`Builder::build`] checks the values.

use super::Builder;
use crate::client::TlsProvider;
use crate::creds::Credentials;
use crate::s3::Validate;
use longshore_dns::Family;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

impl Builder {
    /// Read and write through the cache `setup` describes: each request
    /// goes to the shard that owns its key, and to the origin when the
    /// shard cannot answer it (see [`super::super::Route`]). Each I/O
    /// thread keeps a second store, for the cache, with as many
    /// connections as its first; one more thread learns the cache's map.
    pub fn cache(mut self, setup: crate::client::CacheSetup) -> Builder {
        self.cache = Some(setup);
        self
    }

    /// Host header and DNS name of the store: `bucket.endpoint`, or the
    /// endpoint's own name with [`Builder::bucket_in_path`]. An IPv4 or
    /// IPv6 literal (with or without brackets for IPv6) connects straight
    /// to that address on [`Builder::port`] without reading
    /// `/etc/resolv.conf` or running DNS unless [`Builder::address`] supplies
    /// the connection address. With automatic detection, the Host header
    /// and signature carry the literal, bracketed for IPv6, with the port
    /// when it differs from the scheme's default. Use a DNS name for HTTPS
    /// over IPv6 because [`Builder::build`] rejects IPv6 literal hosts with
    /// [`Builder::tls`].
    pub fn host(mut self, host: &str) -> Builder {
        self.host = host.into();
        self
    }

    /// `Some(bucket)` addresses the bucket in the path, `/bucket/key` on
    /// [`Builder::host`], as self-hosted S3-compatible stores commonly expect.
    pub fn bucket_in_path(mut self, bucket: Option<String>) -> Builder {
        self.bucket_in_path = bucket;
        self
    }

    /// The store's TCP port. 80 by default; HTTPS stores commonly use 443.
    pub fn port(mut self, port: u16) -> Builder {
        self.port = port;
        self
    }

    /// The region requests are signed for, such as `us-east-1`.
    pub fn region(mut self, region: &str) -> Builder {
        self.region = region.into();
        self
    }

    /// The credentials to start with.
    pub fn credentials(mut self, credentials: Credentials) -> Builder {
        self.credentials = credentials;
        self
    }

    /// A file to reread credentials from, in the form
    /// [`Credentials::parse`] reads. Each I/O thread rereads it every
    /// [`Builder::credentials_reread_secs`] and, when its contents differ
    /// from the credentials in use, tries the new ones with one request
    /// and adopts them if the store accepts them (see
    /// [`Builder::credentials_validate`]). Temporary credentials expire, so
    /// a client that runs longer than they last needs this. The path must
    /// be absolute and UTF-8.
    pub fn credentials_file(mut self, file: Option<PathBuf>) -> Builder {
        self.credentials_file = file;
        self
    }

    /// Seconds between rereads of [`Builder::credentials_file`]. 60 by default.
    pub fn credentials_reread_secs(mut self, secs: u64) -> Builder {
        self.credentials_reread_secs = secs;
        self
    }

    /// The request that proves new credentials before they are adopted.
    /// The default lists one key in the whole bucket. Credentials that may
    /// list only under a prefix need that prefix here, or they are never
    /// adopted. [`Client::credential_reloads`](crate::client::Client::credential_reloads) counts both outcomes.
    pub fn credentials_validate(mut self, validate: Validate) -> Builder {
        self.credentials_validate = validate;
        self
    }

    /// Send a CRC-64/NVME with every stored body, which the store checks.
    /// On by default. It is one more pass over the body: a plain upload
    /// from one thread ran at 16 GB/s with it and 37 GB/s without. Off
    /// affects plain stores and multipart uploads (see
    /// [`Client::upload_begin`](crate::client::Client::upload_begin)). [`Client::store_no_clobber`](crate::client::Client::store_no_clobber) always sends
    /// one, since a retry refused because an object exists compares it to
    /// tell this call's own write from someone else's.
    pub fn checksums(mut self, checksums: bool) -> Builder {
        self.checksums = checksums;
        self
    }

    /// HTTPS, verified against the public root certificates.
    pub fn tls(mut self, tls: bool) -> Builder {
        self.tls = tls;
        self
    }

    /// The library HTTPS uses, when several are compiled in. Unset, the
    /// first compiled in of AWS-LC, ring and rustls
    /// ([`TlsProvider::preferred`]). One that is not compiled in makes
    /// [`Builder::build`] fail with an error naming its feature.
    pub fn tls_provider(mut self, provider: TlsProvider) -> Builder {
        self.tls_provider = Some(provider);
        self
    }

    /// I/O threads. Each is an independent store with its own connections
    /// and buffers. One fills a fast card with plain uploads; more are for
    /// HTTPS and downloads, which one core bounds.
    pub fn threads(mut self, threads: u32) -> Builder {
        self.threads = threads;
        self
    }

    /// Pin thread `n` to CPU `first + n * step`. On a machine with several
    /// NUMA nodes, choose CPUs on the network card's node. Refused on macOS.
    pub fn pin(mut self, first_step: Option<(usize, usize)>) -> Builder {
        self.pin = first_step;
        self
    }

    /// Use the portable readiness backend (`epoll` on Linux) instead of
    /// `io_uring`. On macOS the portable backend (`kqueue`) is always used.
    pub fn portable(mut self, portable: bool) -> Builder {
        self.portable = portable;
        self
    }

    /// `TCP_NODELAY` on the connections to the store: on by default.
    ///
    /// On, a request's head and a small body are sent as soon as they are
    /// written. Off, the kernel holds back a small segment while an earlier
    /// one is unacknowledged (Nagle's algorithm), and with a server that
    /// delays its acknowledgments (most do, by up to 40 ms on Linux) a small
    /// store waits about that long for nothing: measured between two DGX
    /// Sparks, 4 KiB stores on 8 connections went from about 190 a second
    /// to 56,000. Large bodies fill whole segments and gain nothing either
    /// way. Turn it off only on a link where the number of packets costs
    /// more than the latency of small requests, such as a metered or
    /// congested one.
    pub fn no_delay(mut self, on: bool) -> Builder {
        self.no_delay = on;
        self
    }

    /// Whether [`Builder::portable`] is set.
    pub fn is_portable(&self) -> bool {
        self.portable
    }

    /// Connections per I/O thread. Like the limits after it, this one is
    /// per thread.
    pub fn connections(mut self, connections: u32) -> Builder {
        self.connections = connections;
        self
    }

    /// Buffers lent to callers. An operation holds one while it runs.
    pub fn buffers(mut self, buffers: u32) -> Builder {
        self.buffers = buffers;
        self
    }

    /// Bytes per buffer, which is the largest object one operation moves.
    pub fn buffer_size(mut self, bytes: u32) -> Builder {
        self.buffer_size = bytes;
        self
    }

    /// Size in bytes of each connection's TLS send and receive staging buffers
    /// when [`Builder::tls`] is enabled.
    ///
    /// By default, HTTPS uses two large buffers per connection and raises the
    /// large buffer size to at least 256 KiB. An explicit size places both
    /// staging buffers in the aligned pool and keeps the configured
    /// [`Builder::buffer_size`] for object bodies.
    ///
    /// The size must be at least
    /// [`longshore_http_client::client::TLS_BUFFER_MIN`] and at most 1 GiB.
    /// The pool allocates the size rounded up to a 4096-byte page boundary.
    pub fn tls_buffer_size(mut self, bytes: u32) -> Builder {
        self.tls_buffer_size = Some(bytes);
        self
    }

    /// Operations in progress at most, per thread. Others wait. Each begun
    /// upload stream keeps one of them for its abort, so
    /// [`Builder::streams`] must be below this.
    pub fn operations(mut self, operations: u32) -> Builder {
        self.operations = operations;
        self
    }

    /// Upload streams open at once, per client (see
    /// [`Client::upload`](crate::client::Client::upload)). By default 4, or
    /// one fewer than [`Builder::operations`] if that is smaller. Opening
    /// one more waits until one ends. Each stream that has begun its upload
    /// holds one buffer for its list of parts, and one operation slot kept
    /// for aborting it, until it ends. That slot is on the thread the
    /// buffer came from, and every stream may be on one thread, so
    /// [`Builder::build`] refuses as many streams as operations or more:
    /// their requests would have no slot left. 0 turns streams off:
    /// [`Client::upload`](crate::client::Client::upload) then fails at once
    /// with [`Error::NoStreams`](crate::client::Error::NoStreams).
    pub fn streams(mut self, streams: u32) -> Builder {
        self.streams = Some(streams);
        self
    }

    /// The smallest part the store takes, in bytes: 5 MiB, as on Amazon
    /// S3, by default. An upload stream sends each buffer as one part, so
    /// opening one fails while [`Builder::buffer_size`] is below this.
    pub fn part_min(mut self, bytes: u64) -> Builder {
        self.part_min = bytes;
        self
    }

    /// Waiters preallocated per pool on each thread. Waiting beyond this
    /// grows the queue rather than refusing callers.
    pub fn waiters(mut self, waiters: u32) -> Builder {
        self.waiters = waiters;
        self
    }

    /// The address family to resolve and connect with. IPv4 by default.
    pub fn family(mut self, family: Family) -> Builder {
        self.family = family;
        self
    }

    /// See [`longshore_dns::Config::prefer_large_segments`].
    pub fn prefer_large_segments(mut self, bytes: Option<usize>) -> Builder {
        self.prefer_large_segments = bytes;
        self
    }

    /// Nameservers to ask. Empty reads `/etc/resolv.conf`.
    pub fn nameservers(mut self, nameservers: Vec<SocketAddr>) -> Builder {
        self.nameservers = nameservers;
        self
    }

    /// Connect here and resolve nothing, for a store at a known address.
    /// See [`Builder::host`] for automatic address selection.
    pub fn address(mut self, address: Option<SocketAddr>) -> Builder {
        self.address = address;
        self
    }

    /// Time limit for a single HTTP request attempt before it is cancelled
    /// and retried or failed. 60 s by default. Must be at least 50 ms, the
    /// I/O thread's timer tick, and fit in `u64` nanoseconds.
    pub fn request_timeout(mut self, timeout: Duration) -> Builder {
        self.request_timeout = timeout;
        self
    }

    /// Attempts per operation, including the first. 4 by default. Must be
    /// at least 1. Lowering this together with [`Builder::request_timeout`]
    /// also bounds how long dropping a client waits for in-flight requests
    /// to end against an unresponsive store or an unresolvable name: an
    /// operation ends within about
    /// `2 × attempts_max × (2 × request_timeout + backoff_max)`, not
    /// counting time it waits for a free connection. With a
    /// [`Builder::cache`], one sent to the cache first and then to the
    /// origin may also wait the cache's deadline before it goes there.
    pub fn attempts_max(mut self, attempts: u32) -> Builder {
        self.attempts_max = attempts;
        self
    }

    /// First delay after a slow-down response, doubling up to
    /// [`Builder::backoff_max`], and the pause between lookups while the
    /// host's address is unknown. 200 ms by default. Must be at least
    /// 50 ms, fit in `u64` nanoseconds and be at most [`Builder::backoff_max`].
    pub fn backoff(mut self, backoff: Duration) -> Builder {
        self.backoff = backoff;
        self
    }

    /// Longest delay between retries after a slow-down response. 5 s by
    /// default. Must be at least [`Builder::backoff`] and fit in `u64`
    /// nanoseconds.
    pub fn backoff_max(mut self, backoff_max: Duration) -> Builder {
        self.backoff_max = backoff_max;
        self
    }
}
