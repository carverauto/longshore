// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A client that reads and writes through a cache: each request goes to
//! the shard that owns its key, and to the origin when the shard cannot
//! answer it, on one lane driven by hand in the simulator. The shard is an
//! in-tree server of its own, holding other bytes than the origin's under
//! the same key, so that what the caller receives says where it was read.

#[cfg(test)]
#[path = "../store/common/mod.rs"]
mod common;
#[cfg(test)]
mod routed {
    use super::common::*;
    use longshore_s3::client::{Buffer, Client, Layout, Output, Pending, Route, Worker, NOTICES};
    use longshore_s3::membership::Membership;
    use longshore_s3::report::End;
    use longshore_s3::shards::{Node, Shards};
    use std::future::Future;
    use std::pin::pin;
    use std::sync::Arc;
    use std::task::{Context, Poll, Waker};

    /// The shard of the cache.
    const SHARD: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 90)), 9100);
    /// An address nothing listens at.
    const GONE: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 91)), 9100);
    const LEN: usize = 1000;
    const OPS: u32 = 4;
    const DEADLINE: u64 = 50 * MS;

    /// Sockets: the origin's listener and connections, the store's, then the
    /// shard's listener and connections and the cache store's. Large buffers:
    /// the origin's pairs, two lent, the shard's pairs; then the small ones.
    const ROUTED: Limits = Limits::BASE
        .with_sockets_max(1 + 2 * CONNS + 1 + 2 * CONNS)
        .with_buffers(8 + 2 * CONNS)
        .with_buffer_size(BUF)
        .with_small_buffers(2 * CONNS)
        .with_small_buffer_size(HEAD_MAX)
        .with_ops_max(64);

    struct Rig {
        io: SimIo,
        worker: Worker,
        origin: Server,
        shard: Server,
        out: Completions,
        client: Client,
        membership: Arc<Membership>,
    }

    /// A store of `CONNS` connections at `addr` from socket `sock`, head
    /// buffer `head` and tokens `tokens`, path-style for `bucket` if given.
    fn store(
        addr: SocketAddr,
        (sock, head, tokens): (u32, u32, u64),
        bucket: Option<&str>,
    ) -> Config {
        let http = http_config(sock, head, tokens);
        Config::new(
            longshore_s3::s3::Vendor::S3,
            "bucket.objects.test".into(),
            "us-test-1".into(),
            Credentials::new("AKIDEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY").unwrap(),
            http,
            Endpoint::Fixed(addr),
        )
        .with_bucket_in_path(bucket.map(str::to_string))
        .with_port(addr.port())
        .with_requests_max(OPS + NOTICES)
        .with_attempts_max(if bucket.is_some() { 1 } else { 3 })
        .with_backoff_ns(20 * MS)
        .with_backoff_max_ns(100 * MS)
    }

    /// A server listening on socket `listener`, its connections from socket
    /// `first_sock` and its buffers from `first_buf`.
    fn server((listener, first_sock): (u32, u32), first_buf: u32, tokens: u64) -> Server {
        Server::new(
            server::ServerConfig::builder(
                Sock::new(listener),
                CONNS,
                first_sock,
                first_buf,
                BUF,
                tokens,
            )
            .head_max(2048)
            .objects_max(8)
            .build()
            .unwrap(),
        )
    }

    /// A lane through the cache whose one shard is at `at`, its server
    /// listening at `SHARD`.
    fn rig(at: SocketAddr) -> Rig {
        let mut io = SimIo::new(ROUTED, 7, Faults::default());
        // The origin's store has sockets 1 to CONNS; its server those after.
        let mut origin = server((0, 1 + CONNS), 0, 2 << 40);
        let _: SocketAddr = origin.start(&mut io, ADDR).unwrap();
        let shard_sock = 1 + 2 * CONNS;
        let mut shard = server((shard_sock, shard_sock + 1), 8, 4 << 40);
        shard.serve_bucket_in_path("bucket");
        let _: SocketAddr = shard.start(&mut io, SHARD).unwrap();
        let smalls = ROUTED.buffers();
        let origin_store = store(ADDR, (1, smalls, 1 << 40), None);
        let cache_store = store(
            SHARD,
            (shard_sock + 1 + CONNS, smalls + CONNS, 3 << 40),
            Some("bucket"),
        );
        let membership = Arc::new(Membership::new());
        let node = Node::new(b"cache-0", Some(at.ip()), &[at.port()]).unwrap();
        assert!(membership.publish(&Shards::new().with(node).unwrap()));
        let route = Route::new(
            S3::new(cache_store),
            Arc::clone(&membership),
            "bucket",
            DEADLINE,
        );
        let layout = Layout::new(OPS, TX, 2, 7 << 40, 10 * MS);
        let (worker, lane) = Worker::new(&mut io, S3::new(origin_store), layout).unwrap();
        let mut worker = worker.with_route(route);
        worker.start(&mut io);
        Rig {
            io,
            worker,
            origin,
            shard,
            out: Completions::new(32),
            // The simulator lives in the rig beside the client.
            client: unsafe { Client::over(vec![lane]) },
            membership,
        }
    }

    impl Rig {
        fn pump(&mut self) {
            self.worker.turn(&mut self.io);
            self.io
                .tick(true, &mut self.out)
                .expect("simulation deadlock");
            while let Some(c) = self.out.pop() {
                if !self.worker.on_completion(&mut self.io, c)
                    && !self.origin.on_completion(&mut self.io, c)
                {
                    assert!(self.shard.on_completion(&mut self.io, c), "unrouted {c:?}");
                }
            }
            self.worker.turn(&mut self.io);
        }

        fn run<T: Output>(&mut self, pending: Pending<T>) -> T {
            let mut pending = pin!(pending);
            let mut cx = Context::from_waker(Waker::noop());
            for _ in 0..100_000 {
                if let Poll::Ready(v) = pending.as_mut().poll(&mut cx) {
                    return v;
                }
                self.pump();
            }
            panic!("the operation did not end");
        }

        fn buffer(&mut self) -> Buffer {
            let client = self.client.clone();
            let mut taking = pin!(client.buffer());
            let mut cx = Context::from_waker(Waker::noop());
            for _ in 0..100_000 {
                if let Poll::Ready(b) = taking.as_mut().poll(&mut cx) {
                    return b;
                }
                self.pump();
            }
            panic!("no buffer came back");
        }

        /// `key` at the origin and at the shard, with other bytes at each.
        fn both(&mut self, key: &str) {
            let _: Option<&[u8]> = self.origin.store_object(&format!("/{key}"), &[b'o'; LEN]);
            let _: Option<&[u8]> = self.shard.store_object(&format!("/{key}"), &[b'c'; LEN]);
        }

        /// Fetch `key`: the byte its body is made of.
        fn fetched(&mut self, key: &str) -> u8 {
            let into = self.buffer();
            let (got, into) = self.run(self.client.fetch(key, into));
            assert_eq!(got, Ok(Some(LEN)), "{key}");
            into.as_slice()[0]
        }

        fn wait(&mut self, ns: u64) {
            let until = self.io.now_ns() + ns;
            while self.io.now_ns() < until {
                self.pump();
            }
        }
    }

    #[test]
    fn a_read_goes_to_the_shard_that_owns_its_key() {
        let mut r = rig(SHARD);
        r.both("k");
        assert_eq!(r.fetched("k"), b'c', "read at the shard");
        assert_eq!((r.shard.requests(), r.origin.requests()), (1, 0));
    }

    #[test]
    fn a_part_of_an_upload_is_read_at_the_origin_and_never_at_the_shard() {
        let mut r = rig(SHARD);
        r.both("k");
        let upload = r
            .run(r.client.upload_begin("k"))
            .expect("the origin begins the upload");
        let mut body = r.buffer();
        body.as_mut_slice()[..LEN].fill(b'p');
        let (stored, _body) = r.run(r.client.upload_part("k", &upload, 1, body, LEN));
        assert!(stored.is_ok(), "{stored:?}");
        let shard_before = r.shard.requests();
        let into = r.buffer();
        let budget = longshore_s3::client::Budget::UNLIMITED;
        let (read, into) = r.run(r.client.get_part("k", &upload, 1, None, into, budget));
        let End::Answered(a) = read.expect("sent").end() else {
            panic!("not answered")
        };
        assert_eq!((a.status(), a.body_len()), (200, LEN as u32));
        assert_eq!(&into.as_slice()[..LEN], &[b'p'; LEN][..]);
        assert_eq!(r.shard.requests(), shard_before, "the shard is not asked");
    }

    #[test]
    fn a_shard_that_cannot_be_reached_sends_the_read_to_the_origin_at_once() {
        let mut r = rig(GONE);
        r.both("k");
        let asked = r.io.now_ns();
        assert_eq!(r.fetched("k"), b'o', "read at the origin");
        assert!(
            r.io.now_ns() - asked < DEADLINE,
            "without waiting for the deadline"
        );
    }

    #[test]
    fn a_shard_that_answers_503_sends_the_read_to_the_origin() {
        let mut r = rig(SHARD);
        r.both("k");
        r.shard.script(Behavior::Status(503));
        assert_eq!(r.fetched("k"), b'o');
        assert_eq!(
            r.shard.requests(),
            1,
            "asked once: the origin retries, not the shard"
        );
    }

    #[test]
    fn a_shard_that_is_slow_is_left_at_the_deadline_for_the_origin() {
        let mut r = rig(SHARD);
        r.both("k");
        r.shard.script(Behavior::Stall);
        let asked = r.io.now_ns();
        assert_eq!(r.fetched("k"), b'o', "the origin's, once");
        let took = r.io.now_ns() - asked;
        assert!((DEADLINE..DEADLINE + 200 * MS).contains(&took), "{took} ns");
    }

    #[test]
    fn a_write_goes_through_the_owner_and_one_around_it_is_told_afterwards() {
        let mut r = rig(GONE);
        let mut body = r.buffer();
        body.as_mut_slice()[..LEN].fill(b'w');
        let (stored, _body) = r.run(r.client.store("w", body, LEN));
        assert_eq!(stored, Ok(()));
        assert_eq!(
            r.origin.object_len("/w"),
            Some(LEN as u32),
            "written around"
        );
        assert_eq!(r.worker.route().unwrap().untold(), 1);
        // Read from the origin while the owner has not been told.
        let _: Option<&[u8]> = r.shard.store_object("/w", &[b'c'; LEN]);
        assert_eq!(r.fetched("w"), b'w');
        // The owner answers again, at the address the map now gives it.
        let back = Node::new(b"cache-0", Some(SHARD.ip()), &[SHARD.port()]).unwrap();
        assert!(r.membership.publish(&Shards::new().with(back).unwrap()));
        r.shard
            .script(Behavior::Raw(b"HTTP/1.1 204 No Content\r\n\r\n"));
        r.wait(100 * MS);
        assert_eq!(r.worker.route().unwrap().untold(), 0, "told");
        assert_eq!(r.fetched("w"), b'c', "read through the owner again");
    }

    #[test]
    fn a_copy_goes_to_the_owner_of_its_destination() {
        let mut r = rig(SHARD);
        r.both("src");
        r.both("dst");
        let copied = r.run(r.client.copy("src", "dst"));
        assert_eq!(copied, Ok(true));
        assert_eq!(
            (r.shard.requests(), r.origin.requests()),
            (1, 0),
            "the owner of the destination copies it"
        );
        assert_eq!(r.worker.route().unwrap().untold(), 0);
        assert_eq!(r.fetched("dst"), b'c', "read through the owner");
    }

    #[test]
    fn a_copy_around_an_owner_that_cannot_be_reached_is_told_afterwards() {
        let mut r = rig(GONE);
        r.both("src");
        let _: Option<&[u8]> = r.shard.store_object("/dst", &[b'c'; LEN]);
        let copied = r.run(r.client.copy("src", "dst"));
        assert_eq!(copied, Ok(true));
        assert_eq!(
            r.origin.object_len("/dst"),
            Some(LEN as u32),
            "copied around"
        );
        assert_eq!(
            r.worker.route().unwrap().untold(),
            1,
            "its destination is kept for a notice"
        );
        // The owner answers again but stalls, and still holds the
        // destination as it was: the destination is read from the origin
        // at once until the owner is told.
        let back = Node::new(b"cache-0", Some(SHARD.ip()), &[SHARD.port()]).unwrap();
        assert!(r.membership.publish(&Shards::new().with(back).unwrap()));
        r.shard.script(Behavior::Stall);
        let asked = r.io.now_ns();
        assert_eq!(
            r.fetched("dst"),
            b'o',
            "the copy, not the owner's old object"
        );
        assert!(r.io.now_ns() - asked < DEADLINE, "without asking the owner");
    }

    #[test]
    fn a_write_around_the_owner_whose_answers_were_lost_is_told_afterwards() {
        let mut r = rig(GONE);
        r.both("w");
        for _ in 0..3 {
            r.origin.script(Behavior::ApplyThenClose);
        }
        let erased = r.run(r.client.erase("w"));
        assert!(erased.is_err(), "no answer came back: {erased:?}");
        assert_eq!(r.origin.object_len("/w"), None, "but the origin erased it");
        assert_eq!(
            r.worker.route().unwrap().untold(),
            1,
            "a write that may have landed is kept for a notice"
        );
    }

    #[test]
    fn a_lane_with_no_shards_reads_from_the_origin() {
        let mut r = rig(SHARD);
        assert!(r.membership.publish(&Shards::new()));
        r.wait(30 * MS);
        r.both("k");
        assert_eq!(r.fetched("k"), b'o');
        assert_eq!(r.shard.requests(), 0);
    }
}
