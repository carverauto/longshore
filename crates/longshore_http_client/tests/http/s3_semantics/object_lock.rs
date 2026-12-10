// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! In-tree server Object Lock setup, header validation, and multi-version tests.

use super::common::*;
use super::origin::{request, with_body, Answer, Origin};
use longshore_http_client::server::{LockMode, LockPeriod};

pub(super) const CHECKSUM: &str = "x-amz-checksum-crc64nvme: AAAAAAAAAAAA";
pub(super) const BYPASS: &str = "x-amz-bypass-governance-retention: true";
const SOCK: Sock = Sock::new(1 + CONNS * 2);
const CONNECT: u64 = 3 << 40;
const SEND: u64 = CONNECT + 1;
const RECV: u64 = CONNECT + 2;

fn dummy_checksum(_body: &[u8]) -> [u8; 12] {
    *b"AAAAAAAAAAAA"
}

pub(super) struct LockWorld {
    pub(super) io: SimIo,
    pub(super) server: Server,
    out: Completions,
    got: u32,
    connected: bool,
}

impl LockWorld {
    pub(super) fn new(seed: u64, objects_max: u32) -> Self {
        let mut io = SimIo::new(LIMITS, seed, Faults::default());
        let cfg =
            server::ServerConfig::builder(Sock::new(0), CONNS, 1 + CONNS, CONNS, BUF, 2 << 40)
                .head_max(HEAD_MAX)
                .objects_max(objects_max)
                .checksum(dummy_checksum)
                .build()
                .unwrap();
        let mut server = Server::new(cfg);
        let _: SocketAddr = server.start(&mut io, ADDR).unwrap();
        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
            .unwrap();
        io.submit(
            Token::new(CONNECT),
            Op::Connect {
                sock: SOCK,
                addr: ADDR,
            },
        )
        .unwrap();
        let mut lw = Self {
            io,
            server,
            out: Completions::new(16),
            got: 0,
            connected: false,
        };
        lw.drive(&|_, _, connected| connected);
        lw
    }

    pub(super) fn exchange(&mut self, req: &[u8]) -> Answer {
        self.io.buf(TX)[..req.len()].copy_from_slice(req);
        self.got = 0;
        self.io
            .submit(
                Token::new(SEND),
                Op::Send {
                    sock: SOCK,
                    buf: TX,
                    off: 0,
                    len: req.len() as u32,
                    zero_copy: false,
                },
            )
            .unwrap();
        self.recv();
        self.drive(&|io, got, _| head_end(&io.buf(RX)[..got as usize]).is_some());
        let head_len = head_end(&self.io.buf(RX)[..self.got as usize]).unwrap();
        let head = String::from_utf8(self.io.buf(RX)[..head_len - 4].to_vec()).unwrap();
        let mut lines: Vec<String> = head.split("\r\n").map(str::to_owned).collect();
        let status = lines.remove(0);
        let code: u16 = status[9..12].parse().unwrap();
        let length = lines
            .iter()
            .find_map(|l| l.strip_prefix("Content-Length: "))
            .map_or(0, |v| v.parse::<usize>().unwrap());
        let bodiless = req.starts_with(b"HEAD ") || matches!(code, 204 | 304);
        let total = head_len + if bodiless { 0 } else { length };
        if (self.got as usize) < total {
            self.recv();
            self.drive(&|_, got, _| got as usize >= total);
        }
        assert_eq!(self.got as usize, total);
        let body = self.io.buf(RX)[head_len..total].to_vec();
        Answer {
            status,
            lines,
            body,
        }
    }

    fn recv(&mut self) {
        self.io
            .submit(
                Token::new(RECV),
                Op::Recv {
                    sock: SOCK,
                    buf: RX,
                    off: self.got,
                    len: BUF - self.got,
                },
            )
            .unwrap();
    }

    fn drive(&mut self, stop: &dyn Fn(&mut SimIo, u32, bool) -> bool) {
        let Self {
            io,
            server,
            out,
            got,
            connected,
        } = self;
        sealed(|| {
            while !stop(io, *got, *connected) {
                io.tick(true, out).expect("simulation deadlock");
                while let Some(c) = out.pop() {
                    match c.token().get() {
                        HEARTBEAT => io
                            .submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                            .unwrap(),
                        CONNECT => {
                            assert_eq!(c.result(), 0);
                            *connected = true;
                        }
                        SEND => assert!(c.result() > 0),
                        RECV => {
                            assert!(c.result() > 0);
                            *got += u32::try_from(c.result()).unwrap();
                            if !stop(io, *got, *connected) {
                                io.submit(
                                    Token::new(RECV),
                                    Op::Recv {
                                        sock: SOCK,
                                        buf: RX,
                                        off: *got,
                                        len: BUF - *got,
                                    },
                                )
                                .unwrap();
                            }
                        }
                        _ => assert!(server.on_completion(io, c)),
                    }
                }
            }
        });
    }
}

fn head_end(bytes: &[u8]) -> Option<usize> {
    bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|at| at + 4)
}

#[test]
fn simio_advance_secs_and_ns_advance_virtual_clock() {
    let mut io = SimIo::new(LIMITS, 1, Faults::default());
    let base_secs = io.unix_secs();
    assert_eq!(io.now_ns(), 0);
    assert_eq!(base_secs, 1_767_225_600);
    io.advance_ns(500_000_000);
    assert_eq!(io.now_ns(), 500_000_000);
    assert_eq!(io.unix_secs(), base_secs);
    io.advance_secs(90);
    assert_eq!(io.now_ns(), 90_500_000_000);
    assert_eq!(io.unix_secs(), base_secs + 90);
}

#[test]
fn disabled_object_lock_preserves_legacy_behavior_and_handles_subresources() {
    let mut o = Origin::new(100);
    assert!(!o.server().object_lock_enabled());
    let get_cfg = o.exchange(&request("GET", "/?object-lock", &[]));
    assert_eq!(get_cfg.status, "HTTP/1.1 404 Not Found");
    assert!(get_cfg
        .text()
        .contains("ObjectLockConfigurationNotFoundError"));

    for req in [
        request("GET", "/k?retention", &[]),
        with_body("PUT", "/k?retention", &[CHECKSUM], b"<Retention/>"),
        request("GET", "/k?legal-hold", &[]),
        with_body(
            "PUT",
            "/k?legal-hold",
            &[CHECKSUM],
            b"<LegalHold><Status>ON</Status></LegalHold>",
        ),
    ] {
        let a = o.exchange(&req);
        assert_eq!(a.status, "HTTP/1.1 400 Bad Request");
        assert!(a.text().contains("<Code>InvalidRequest</Code>"));
    }

    let cfg_xml = b"<ObjectLockConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
        <ObjectLockEnabled>Enabled</ObjectLockEnabled>\
        <Rule><DefaultRetention><Mode>GOVERNANCE</Mode><Days>7</Days></DefaultRetention></Rule>\
        </ObjectLockConfiguration>";
    let no_ver = o.exchange(&with_body("PUT", "/?object-lock", &[CHECKSUM], cfg_xml));
    assert_eq!(no_ver.status, "HTTP/1.1 400 Bad Request");
    assert!(no_ver.text().contains("<Code>InvalidBucketState</Code>"));

    o.server().keep_versions();
    let no_sum = o.exchange(&with_body("PUT", "/?object-lock", &[], cfg_xml));
    assert_eq!(no_sum.status, "HTTP/1.1 400 Bad Request");
    assert!(no_sum.text().contains("<Code>InvalidRequest</Code>"));

    let ok = o.exchange(&with_body("PUT", "/?object-lock", &[CHECKSUM], cfg_xml));
    assert_eq!(ok.status, "HTTP/1.1 200 OK");
    assert!(o.server().object_lock_enabled());

    let got = o.exchange(&request("GET", "/?object-lock", &[]));
    assert_eq!(got.status, "HTTP/1.1 200 OK");
    assert_eq!(got.header("Content-Type"), Some("application/xml"));
    assert!(got
        .text()
        .contains("<ObjectLockEnabled>Enabled</ObjectLockEnabled>"));
    assert!(got.text().contains("<Days>7</Days>"));
}

#[test]
fn put_validation_integrity_and_invalid_arguments() {
    let mut w = LockWorld::new(101, 8);
    w.server.enable_object_lock(None);

    let no_sum = w.exchange(&with_body(
        "PUT",
        "/k",
        &[
            "x-amz-object-lock-mode: GOVERNANCE",
            "x-amz-object-lock-retain-until-date: 2026-01-02T00:00:00Z",
        ],
        b"hi",
    ));
    assert_eq!(no_sum.status, "HTTP/1.1 400 Bad Request");
    assert!(no_sum.text().contains("<Code>InvalidRequest</Code>"));

    let bad_sum = w.exchange(&with_body(
        "PUT",
        "/k",
        &[
            "x-amz-checksum-crc64nvme: BBBBBBBBBBBB",
            "x-amz-object-lock-legal-hold: ON",
        ],
        b"hi",
    ));
    assert_eq!(bad_sum.status, "HTTP/1.1 400 Bad Request");
    assert!(bad_sum.text().contains("<Code>BadDigest</Code>"));

    let bad_args = [
        vec![
            CHECKSUM,
            "x-amz-object-lock-mode: BOGUS",
            "x-amz-object-lock-retain-until-date: 2026-01-02T00:00:00Z",
        ],
        vec![CHECKSUM, "x-amz-object-lock-mode: COMPLIANCE"],
        vec![
            CHECKSUM,
            "x-amz-object-lock-retain-until-date: 2026-01-02T00:00:00Z",
        ],
        vec![
            CHECKSUM,
            "x-amz-object-lock-mode: GOVERNANCE",
            "x-amz-object-lock-retain-until-date: 2026-01-01T00:00:00Z",
        ],
        vec![
            CHECKSUM,
            "x-amz-object-lock-mode: GOVERNANCE",
            "x-amz-object-lock-retain-until-date: not-a-date",
        ],
        vec![
            CHECKSUM,
            "x-amz-object-lock-mode: GOVERNANCE",
            "x-amz-object-lock-retain-until-date: 2026-01-02T00:00:00+00:00",
        ],
        vec![
            CHECKSUM,
            "x-amz-object-lock-mode: GOVERNANCE",
            "x-amz-object-lock-retain-until-date: 2026-01-02t00:00:00z",
        ],
        vec![CHECKSUM, "x-amz-object-lock-legal-hold: MAYBE"],
    ];
    for headers in bad_args {
        let a = w.exchange(&with_body("PUT", "/k", &headers, b"hi"));
        assert_eq!(a.status, "HTTP/1.1 400 Bad Request", "{headers:?}");
        assert!(a.text().contains("<Code>InvalidArgument</Code>"));
    }
    assert_eq!(w.server.object("/k"), None);
}

#[test]
fn put_does_not_echo_or_fabricate_object_lock_headers() {
    let mut w = LockWorld::new(106, 8);
    w.server.enable_object_lock(None);

    let plain = w.exchange(&with_body("PUT", "/plain", &[CHECKSUM], b"plain"));
    assert_eq!(plain.status, "HTTP/1.1 200 OK");
    assert_eq!(plain.header("x-amz-object-lock-mode"), None);
    let head_plain = w.exchange(&request("HEAD", "/plain", &[]));
    assert_eq!(head_plain.header("x-amz-object-lock-mode"), None);
    assert_eq!(
        head_plain.header("x-amz-object-lock-retain-until-date"),
        None
    );
    assert_eq!(head_plain.header("x-amz-object-lock-legal-hold"), None);

    let locked = w.exchange(&with_body(
        "PUT",
        "/locked",
        &[
            CHECKSUM,
            "x-amz-object-lock-mode: COMPLIANCE",
            "x-amz-object-lock-retain-until-date: 2026-01-02T00:00:00.000Z",
            "x-amz-object-lock-legal-hold: ON",
        ],
        b"worm",
    ));
    assert_eq!(locked.status, "HTTP/1.1 200 OK");
    assert_eq!(locked.header("x-amz-object-lock-mode"), None);
    assert_eq!(locked.header("x-amz-object-lock-retain-until-date"), None);
    assert_eq!(locked.header("x-amz-object-lock-legal-hold"), None);
    for method in ["HEAD", "GET"] {
        let a = w.exchange(&request(method, "/locked", &[]));
        assert_eq!(a.header("x-amz-object-lock-mode"), Some("COMPLIANCE"));
        assert_eq!(
            a.header("x-amz-object-lock-retain-until-date"),
            Some("2026-01-02T00:00:00Z")
        );
        assert_eq!(a.header("x-amz-object-lock-legal-hold"), Some("ON"));
    }
}

#[test]
fn default_retention_days_and_leap_year_clamping() {
    let mut w = LockWorld::new(102, 8);
    w.server
        .enable_object_lock(Some((LockMode::Governance, LockPeriod::Days(3))));
    let put = w.exchange(&with_body(
        "PUT",
        "/hold-only",
        &[CHECKSUM, "x-amz-object-lock-legal-hold: ON"],
        b"data",
    ));
    assert_eq!(put.status, "HTTP/1.1 200 OK");
    let head = w.exchange(&request("HEAD", "/hold-only", &[]));
    assert_eq!(head.header("x-amz-object-lock-mode"), Some("GOVERNANCE"));
    assert_eq!(
        head.header("x-amz-object-lock-retain-until-date"),
        Some("2026-01-04T00:00:00Z")
    );
    assert_eq!(head.header("x-amz-object-lock-legal-hold"), Some("ON"));

    // Jump from 2026-01-01T00:00:00Z to 2028-02-29T12:00:00Z (789 days + 12h).
    w.io.advance_secs(789 * 86_400 + 12 * 3600);
    w.server
        .enable_object_lock(Some((LockMode::Compliance, LockPeriod::Years(1))));
    let leap = w.exchange(&with_body("PUT", "/leap", &[], b"leap"));
    assert_eq!(leap.status, "HTTP/1.1 200 OK");
    let head_leap = w.exchange(&request("HEAD", "/leap", &[]));
    assert_eq!(
        head_leap.header("x-amz-object-lock-retain-until-date"),
        Some("2029-02-28T12:00:00Z")
    );
}

/// A default retention that ends past year 9999 is reported as the latest
/// instant the ISO-8601 format can say, `9999-12-31T23:59:59Z`, never as an
/// earlier date in year 9999 (which would understate what is enforced).
#[test]
fn default_retention_past_year_9999_reports_the_latest_date() {
    let mut w = LockWorld::new(103, 8);
    w.server
        .enable_object_lock(Some((LockMode::Governance, LockPeriod::Days(u32::MAX))));
    let put = w.exchange(&with_body("PUT", "/far", &[CHECKSUM], b"data"));
    assert_eq!(put.status, "HTTP/1.1 200 OK");
    let head = w.exchange(&request("HEAD", "/far", &[]));
    assert_eq!(
        head.header("x-amz-object-lock-retain-until-date"),
        Some("9999-12-31T23:59:59Z")
    );
    let got = w.exchange(&request("GET", "/far?retention", &[]));
    assert_eq!(got.status, "HTTP/1.1 200 OK");
    assert!(got
        .text()
        .contains("<RetainUntilDate>9999-12-31T23:59:59Z</RetainUntilDate>"));
}
