// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Adversarial Gate 2 challenge probes for S3 Object Lock: boundary conditions,
//! differential XML/time behavior, malformed headers, `versionId` max lengths,
//! `alloc_guard`, and `Server` multi-version/lock edge cases.

#[cfg(test)]
mod common;
use common::*;
use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use longshore_s3::client::{Budget, Buffer, Client, Error, Layout, Worker};
use longshore_s3::multipart::{write_manifest, Part};
use longshore_s3::object_lock::{
    write_legal_hold, write_object_lock_configuration, write_retention, DefaultRetention,
    DefaultRetentionPeriod, LegalHold, ObjectLock, ObjectLockConfiguration, ObjectLockError,
    ObjectLockMode, Retention,
};
use longshore_s3::options::Options;
use longshore_s3::report::{Answer, End, Expect, Limit, Put, VersionId, VERSION_ID_MAX};
use longshore_s3::time::{add_utc_years, iso8601_utc, parse_iso8601_utc};
use std::time::{Duration, Instant};

const ONCE: Limit = Limit::new(1, None);
const LEN: u32 = 128;

#[cfg(test)]
fn lock_world(seed: u64) -> World {
    let mut w = world_with(seed, Faults::default(), 4, true);
    w.server.enable_object_lock(None);
    w
}

#[cfg(test)]
fn drive_sealed(w: &mut World, submit: impl FnOnce(&mut S3, &mut SimIo)) -> Answer {
    let target = w.done.len() + 1;
    let World {
        io,
        s3,
        server,
        out,
        done,
    } = w;
    sealed(|| {
        submit(s3, io);
        while done.len() < target {
            io.tick(true, out).expect("simulation deadlock");
            while let Some(c) = out.pop() {
                if c.token().get() == HEARTBEAT {
                    s3.tick(io);
                    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                        .unwrap();
                } else if !s3.on_completion(io, c) {
                    assert!(server.on_completion(io, c), "unrouted completion {c:?}");
                }
            }
            while let Some(d) = s3.poll() {
                done.push(d);
            }
        }
    });
    let Outcome::Report(rep) = done.last().unwrap().outcome() else {
        panic!("expected Outcome::Report");
    };
    let End::Answered(ans) = rep.end() else {
        panic!("expected End::Answered: {rep:?}");
    };
    ans
}

#[cfg(test)]
fn next_token(w: &World) -> u64 {
    (w.done.len() + 1) as u64
}

#[test]
fn probe_iso8601_and_add_utc_years_boundaries() {
    let feb29_2024 = parse_iso8601_utc(b"2024-02-29T23:59:59Z").unwrap();
    assert_eq!(
        &iso8601_utc(add_utc_years(feb29_2024, 1).unwrap()),
        b"2025-02-28T23:59:59Z"
    );
    assert_eq!(
        &iso8601_utc(add_utc_years(feb29_2024, 4).unwrap()),
        b"2028-02-29T23:59:59Z"
    );
    assert_eq!(
        &iso8601_utc(add_utc_years(feb29_2024, 76).unwrap()),
        b"2100-02-28T23:59:59Z"
    );
    assert_eq!(
        &iso8601_utc(add_utc_years(feb29_2024, 376).unwrap()),
        b"2400-02-29T23:59:59Z"
    );

    assert_eq!(parse_iso8601_utc(b"1970-01-01T00:00:00+00:01"), None);
    assert_eq!(parse_iso8601_utc(b"1970-01-01T00:59:59+01:00"), None);
    assert_eq!(parse_iso8601_utc(b"1970-01-01T01:00:00+01:00"), Some(0));
    assert_eq!(
        parse_iso8601_utc(b"1970-01-01T00:00:00-23:59"),
        Some(23 * 3600 + 59 * 60)
    );

    assert_eq!(parse_iso8601_utc(b"1970-01-01T00:00:60Z"), Some(59));
    assert_eq!(parse_iso8601_utc(b"1970-01-01T00:00:60+00:01"), None);
    assert_eq!(
        parse_iso8601_utc(b"2026-01-01T23:59:60.123456789Z"),
        parse_iso8601_utc(b"2026-01-01T23:59:59Z")
    );

    assert_eq!(parse_iso8601_utc(b"2026-01-01T00:00:00.Z"), None);
    assert_eq!(parse_iso8601_utc(b"2026-01-01T00:00:00.1234567890Z"), None);
    assert_eq!(parse_iso8601_utc(b"2026-01-01T00:00:00Z "), None);
    assert_eq!(parse_iso8601_utc(b"2026-01-01T00:00:00Z\n"), None);
    assert_eq!(parse_iso8601_utc(b"2026-01-01T00:00:00+24:00"), None);
    assert_eq!(parse_iso8601_utc(b"2026-01-01T00:00:00+00:60"), None);

    // Offset crossing 9999-12-31T23:59:59Z must either reject or round-trip cleanly.
    if let Some(ts) = parse_iso8601_utc(b"9999-12-31T23:59:59-01:00") {
        let formatted = iso8601_utc(ts);
        assert_eq!(
            parse_iso8601_utc(&formatted),
            Some(ts),
            "round-trip failed for 9999-12-31T23:59:59-01:00 -> {}",
            core::str::from_utf8(&formatted).unwrap()
        );
    }
}

#[test]
fn probe_xml_parser_edge_cases() {
    assert_eq!(Retention::parse(b"<Retention/>"), Ok(None));
    assert_eq!(
        Retention::parse(
            b"<Retention xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"></Retention>"
        ),
        Ok(None)
    );
    assert_eq!(
        Retention::parse(b"<!-- <Mode>GOVERNANCE</Mode> --><Retention/>"),
        Ok(None)
    );
    let expected = Retention::new(
        ObjectLockMode::Compliance,
        parse_iso8601_utc(b"2030-01-01T00:00:00Z").unwrap(),
    );
    assert_eq!(
        Retention::parse(
            b"<Retention><Mode><!-- x -->COMPLIANCE</Mode><RetainUntilDate>2030-01-01T00:00:00Z</RetainUntilDate></Retention>"
        ),
        Ok(Some(expected))
    );
    assert_eq!(
        Retention::parse(
            b"<Retention><Mode><![CDATA[COMPLIANCE]]></Mode><RetainUntilDate>2030-01-01T00:00:00Z</RetainUntilDate></Retention>"
        ),
        Ok(Some(expected))
    );
    assert_eq!(
        LegalHold::parse_xml(b"<LegalHold><Status>&#79;N</Status></LegalHold>"),
        Ok(LegalHold::On)
    );
    for bad_cfg in [
        &b"<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled><Rule><DefaultRetention><Mode>GOVERNANCE</Mode><Days>0</Days></DefaultRetention></Rule></ObjectLockConfiguration>"[..],
        b"<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled><Rule><DefaultRetention><Mode>GOVERNANCE</Mode><Years>0</Years></DefaultRetention></Rule></ObjectLockConfiguration>",
        b"<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled><Rule><DefaultRetention><Mode>GOVERNANCE</Mode><Days>1</Days><Years>1</Years></DefaultRetention></Rule></ObjectLockConfiguration>",
    ] {
        assert_eq!(
            ObjectLockConfiguration::parse(bad_cfg),
            Err(ObjectLockError::Malformed)
        );
    }
}

#[test]
fn probe_xml_writer_exact_buffer_boundaries() {
    let cfg = ObjectLockConfiguration::enabled(Some(
        DefaultRetention::new(
            ObjectLockMode::Compliance,
            DefaultRetentionPeriod::Years(10),
        )
        .unwrap(),
    ));
    let mut big = [0u8; 512];
    let n_cfg = write_object_lock_configuration(&mut big, &cfg).unwrap();
    assert_eq!(
        write_object_lock_configuration(&mut big[..n_cfg], &cfg),
        Some(n_cfg)
    );
    assert_eq!(
        write_object_lock_configuration(&mut big[..n_cfg - 1], &cfg),
        None
    );

    let ret = Retention::new(ObjectLockMode::Governance, 1_800_000_000);
    let n_ret = write_retention(&mut big, Some(&ret)).unwrap();
    assert_eq!(write_retention(&mut big[..n_ret], Some(&ret)), Some(n_ret));
    assert_eq!(write_retention(&mut big[..n_ret - 1], Some(&ret)), None);

    let n_none = write_retention(&mut big, None).unwrap();
    assert_eq!(write_retention(&mut big[..n_none], None), Some(n_none));
    assert_eq!(write_retention(&mut big[..n_none - 1], None), None);

    let n_lh = write_legal_hold(&mut big, LegalHold::Off).unwrap();
    assert_eq!(
        write_legal_hold(&mut big[..n_lh], LegalHold::Off),
        Some(n_lh)
    );
    assert_eq!(write_legal_hold(&mut big[..n_lh - 1], LegalHold::Off), None);
}

#[test]
fn probe_put_options_overrides() {
    let mut w = lock_world(201);
    let t0 = w.io.unix_secs();
    let (t1, t2) = (t0 + 100, t0 + 500);

    let put = Put::default().with_object_lock(
        ObjectLock::new()
            .with_retention(Some(Retention::new(ObjectLockMode::Governance, t1)))
            .with_legal_hold(Some(LegalHold::On)),
    );
    let opts = Options::new()
        .object_lock_mode(ObjectLockMode::Compliance)
        .unwrap()
        .object_lock_retain_until_date(t2)
        .unwrap()
        .object_lock_legal_hold(LegalHold::Off)
        .unwrap();
    w.fill_tx(LEN, 1);
    let tok1 = next_token(&w);
    assert_eq!(
        drive_sealed(&mut w, |s3, io| {
            s3.put_with(io, tok1, "ovr", TX, LEN, &put, &opts, ONCE)
                .unwrap()
        })
        .status(),
        200
    );
    let tok2 = next_token(&w);
    let h1 = drive_sealed(&mut w, |s3, io| {
        s3.head(io, tok2, "ovr", &Expect::default(), ONCE).unwrap()
    });
    assert_eq!(h1.object_lock_mode(), Some(ObjectLockMode::Compliance));
    assert_eq!(h1.object_lock_retain_until(), Some(t2));
    assert_eq!(h1.object_lock_legal_hold(), Some(LegalHold::Off));
}

#[test]
fn probe_options_only_and_content_md5_replaces_crc() {
    let mut w = lock_world(206);
    let t2 = w.io.unix_secs() + 500;
    let opts2 = Options::new()
        .object_lock_mode(ObjectLockMode::Governance)
        .unwrap()
        .object_lock_retain_until_date(t2)
        .unwrap();
    w.fill_tx(LEN, 2);
    let tok3 = next_token(&w);
    let p2 = drive_sealed(&mut w, |s3, io| {
        s3.put_with(
            io,
            tok3,
            "opts-only",
            TX,
            LEN,
            &Put::default(),
            &opts2,
            ONCE,
        )
        .unwrap()
    });
    assert_eq!(p2.status(), 200);

    let n_ret = write_retention(
        w.io.buf(TX),
        Some(&Retention::new(ObjectLockMode::Governance, t2 + 10)),
    )
    .unwrap() as u32;
    let md5_opts = Options::new()
        .header("content-md5", "1B2M2Y8AsgTpgAmY7PhCfg==")
        .unwrap();
    let tok_md5 = next_token(&w);
    assert_eq!(
        drive_sealed(&mut w, |s3, io| {
            s3.put_object_retention_with(
                io,
                tok_md5,
                "opts-only",
                p2.version().as_ref(),
                TX,
                n_ret,
                false,
                &md5_opts,
                ONCE,
            )
            .unwrap()
        })
        .status(),
        200
    );
    let Outcome::Report(rep) = w.done.last().unwrap().outcome() else {
        panic!("expected report");
    };
    let signed_headers_fixed = rep.request().unwrap().signed_headers();
    let signed_headers = core::str::from_utf8(signed_headers_fixed.as_bytes()).unwrap();
    assert!(signed_headers.contains("content-md5"));
    assert!(!signed_headers.contains("x-amz-checksum-crc64nvme"));
}

#[test]
fn probe_max_version_id_url_encoded_alloc_guard() {
    let mut w = lock_world(205);
    let t2 = w.io.unix_secs() + 500;
    let mut raw_vid = [b'/'; VERSION_ID_MAX];
    for (idx, b) in raw_vid.iter_mut().enumerate() {
        *b = match idx % 3 {
            0 => b'+',
            1 => b'/',
            _ => b'=',
        };
    }
    let max_vid = VersionId::new(&raw_vid).unwrap();

    let tok1 = next_token(&w);
    assert_eq!(
        drive_sealed(&mut w, |s3, io| {
            s3.get_object_retention(io, tok1, "k", Some(&max_vid), RX, ONCE)
                .unwrap()
        })
        .status(),
        404
    );

    let n_ret = write_retention(
        w.io.buf(TX),
        Some(&Retention::new(ObjectLockMode::Governance, t2)),
    )
    .unwrap() as u32;
    let tok2 = next_token(&w);
    assert_eq!(
        drive_sealed(&mut w, |s3, io| {
            s3.put_object_retention(io, tok2, "k", Some(&max_vid), TX, n_ret, true, ONCE)
                .unwrap()
        })
        .status(),
        404
    );

    let tok3 = next_token(&w);
    assert_eq!(
        drive_sealed(&mut w, |s3, io| {
            s3.get_object_legal_hold(io, tok3, "k", Some(&max_vid), RX, ONCE)
                .unwrap()
        })
        .status(),
        404
    );

    let n_lh = write_legal_hold(w.io.buf(TX), LegalHold::On).unwrap() as u32;
    let tok4 = next_token(&w);
    assert_eq!(
        drive_sealed(&mut w, |s3, io| {
            s3.put_object_legal_hold(io, tok4, "k", Some(&max_vid), TX, n_lh, ONCE)
                .unwrap()
        })
        .status(),
        404
    );

    let tok5 = next_token(&w);
    assert_eq!(
        drive_sealed(&mut w, |s3, io| {
            s3.erase_version(io, tok5, "k", Some(&max_vid), true, ONCE)
                .unwrap()
        })
        .status(),
        204
    );
}

#[test]
fn probe_copy_onto_locked_key_does_not_copy_lock() {
    let mut w = lock_world(202);
    let until = w.io.unix_secs() + 600;
    let src_put = Put::default().with_object_lock(
        ObjectLock::new()
            .with_retention(Some(Retention::new(ObjectLockMode::Compliance, until)))
            .with_legal_hold(Some(LegalHold::On)),
    );
    w.fill_tx(LEN, 10);
    let tok1 = next_token(&w);
    assert_eq!(
        drive_sealed(&mut w, |s3, io| {
            s3.put(io, tok1, "src", TX, LEN, &src_put, ONCE).unwrap()
        })
        .status(),
        200
    );
    let dst_put = Put::default().with_object_lock(
        ObjectLock::new().with_retention(Some(Retention::new(ObjectLockMode::Compliance, until))),
    );
    let tok2 = next_token(&w);
    let dst_v1 = drive_sealed(&mut w, |s3, io| {
        s3.put(io, tok2, "dst", TX, LEN, &dst_put, ONCE).unwrap()
    })
    .version()
    .unwrap();

    let tok3 = next_token(&w);
    w.s3.copy(&mut w.io, tok3, "src", "dst").unwrap();
    assert_eq!(w.last().outcome(), Outcome::Copied);

    let tok4 = next_token(&w);
    let h_dst_new = drive_sealed(&mut w, |s3, io| {
        s3.head(io, tok4, "dst", &Expect::default(), ONCE).unwrap()
    });
    assert_ne!(h_dst_new.version(), Some(dst_v1));
    assert_eq!(h_dst_new.object_lock_mode(), None);
    assert_eq!(h_dst_new.object_lock_legal_hold(), None);
}

#[test]
fn probe_multipart_complete_applies_default_retention_over_locked_key() {
    let mut w = lock_world(207);
    let t0 = w.io.unix_secs();
    let cfg = ObjectLockConfiguration::enabled(Some(
        DefaultRetention::new(ObjectLockMode::Governance, DefaultRetentionPeriod::Days(1)).unwrap(),
    ));
    let n_cfg = write_object_lock_configuration(w.io.buf(TX), &cfg).unwrap() as u32;
    let tok_cfg = next_token(&w);
    assert_eq!(
        drive_sealed(&mut w, |s3, io| {
            s3.put_object_lock_configuration(io, tok_cfg, TX, n_cfg, ONCE)
                .unwrap()
        })
        .status(),
        200
    );
    let tok_b = next_token(&w);
    w.s3.multipart_begin(&mut w.io, tok_b, "dst", true).unwrap();
    let Outcome::Begun { upload } = w.last().outcome() else {
        panic!("expected begun");
    };
    w.fill_tx(LEN, 12);
    let tok_p = next_token(&w);
    w.s3.multipart_store_part(
        &mut w.io,
        tok_p,
        "dst",
        &upload,
        1,
        TX,
        LEN,
        Checksum::Compute,
    )
    .unwrap();
    let Outcome::PartStored { tag, checksum } = w.last().outcome() else {
        panic!("expected part stored");
    };
    let part = [Part::new(
        1,
        tag,
        checksum.map(longshore_crc::crc64_header_value),
    )];
    let n_man = write_manifest(w.io.buf(TX), &part).unwrap() as u32;
    let tok_c = next_token(&w);
    w.s3.multipart_complete(&mut w.io, tok_c, "dst", &upload, TX, n_man, None)
        .unwrap();
    assert_eq!(w.last().outcome(), Outcome::Stored);
    let tok_hmp = next_token(&w);
    let h_mp = drive_sealed(&mut w, |s3, io| {
        s3.head(io, tok_hmp, "dst", &Expect::default(), ONCE)
            .unwrap()
    });
    assert_eq!(h_mp.object_lock_mode(), Some(ObjectLockMode::Governance));
    assert_eq!(h_mp.object_lock_retain_until(), Some(t0 + 86_400));
}

#[test]
fn probe_batch_delete_marker_on_spaced_key_then_put_then_batch_delete() {
    let mut w = lock_world(203);
    let batch_xml = b"<Delete><Object><Key>never stored</Key></Object></Delete>";
    w.io.buf(TX)[..batch_xml.len()].copy_from_slice(batch_xml);
    let tok1 = next_token(&w);
    w.s3.erase_many(&mut w.io, tok1, TX, batch_xml.len() as u32, RX)
        .unwrap();
    assert!(matches!(w.last().outcome(), Outcome::ErasedMany { .. }));

    w.fill_tx(LEN, 3);
    let tok2 = next_token(&w);
    let p_ns = drive_sealed(&mut w, |s3, io| {
        s3.put(
            io,
            tok2,
            "never stored",
            TX,
            LEN,
            &Put::default().with_no_clobber(true),
            ONCE,
        )
        .unwrap()
    });
    assert_eq!(p_ns.status(), 200);

    w.io.buf(TX)[..batch_xml.len()].copy_from_slice(batch_xml);
    let tok3 = next_token(&w);
    w.s3.erase_many(&mut w.io, tok3, TX, batch_xml.len() as u32, RX)
        .unwrap();
    assert!(matches!(w.last().outcome(), Outcome::ErasedMany { .. }));

    let tok4 = next_token(&w);
    let g_ns = drive_sealed(&mut w, |s3, io| {
        s3.get(io, tok4, "never stored", None, &Expect::default(), RX, ONCE)
            .unwrap()
    });
    assert_eq!(
        g_ns.status(),
        404,
        "after batch delete of existing spaced key, GET must see delete marker (404)"
    );
}

#[test]
fn probe_client_erase_version_max_id_and_bad_key_alloc_guard() {
    let mut io = SimIo::new(LIMITS, 301, Faults::default());
    let mut server = Server::new(
        server::ServerConfig::builder(Sock::new(0), CONNS, 1 + CONNS, 0, BUF, 2 << 40)
            .head_max(HEAD_MAX)
            .objects_max(8)
            .checksum(|b: &[u8]| longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(b)))
            .build()
            .unwrap(),
    );
    server.enable_object_lock(None);
    let _: SocketAddr = server.start(&mut io, ADDR).unwrap();
    let cfg = s3_config(2, true);
    let layout = Layout::new(4, TX, 2, 1 << 30, 10 * MS);
    let (mut worker, lane) = Worker::new(&mut io, S3::new(cfg), layout).unwrap();
    worker.start(&mut io);
    let client = unsafe { Client::over(vec![lane]) };
    let mut out = Completions::new(16);

    let mut cx = Context::from_waker(Waker::noop());
    let mut taking = pin!(client.buffer());
    let buf = loop {
        if let Poll::Ready(b) = taking.as_mut().poll(&mut cx) {
            break b;
        }
        worker.turn(&mut io);
        io.tick(true, &mut out).unwrap();
        while let Some(c) = out.pop() {
            if !worker.on_completion(&mut io, c) {
                assert!(server.on_completion(&mut io, c));
            }
        }
    };

    let raw_vid = [b'/'; VERSION_ID_MAX];
    let max_vid = VersionId::new(&raw_vid).unwrap();
    let budget = Budget::once(Instant::now() + Duration::from_secs(60));
    let mut pending_erase = pin!(client.erase_version("k", Some(&max_vid), true, budget));
    let erase_res = sealed(|| loop {
        if let Poll::Ready(v) = pending_erase.as_mut().poll(&mut cx) {
            break v;
        }
        worker.turn(&mut io);
        io.tick(true, &mut out).unwrap();
        while let Some(c) = out.pop() {
            if !worker.on_completion(&mut io, c) {
                assert!(server.on_completion(&mut io, c));
            }
        }
        worker.turn(&mut io);
    });
    assert!(matches!(
        erase_res.unwrap().end(),
        End::Answered(a) if a.status() == 204
    ));

    let mut pending_bad = pin!(client.get_object_retention("", None, buf, budget));
    let (bad_key_res, _buf): (Result<longshore_s3::report::Report, Error>, Buffer) =
        sealed(|| loop {
            if let Poll::Ready(v) = pending_bad.as_mut().poll(&mut cx) {
                break v;
            }
            worker.turn(&mut io);
            io.tick(true, &mut out).unwrap();
            while let Some(c) = out.pop() {
                if !worker.on_completion(&mut io, c) {
                    assert!(server.on_completion(&mut io, c));
                }
            }
            worker.turn(&mut io);
        });
    assert_eq!(bad_key_res, Err(Error::BadKey));
}

#[cfg(test)]
fn send_canned_head_response(seed: u64, resp: &[u8]) -> Answer {
    let mut io = SimIo::new(LIMITS, seed, Faults::default());
    let _: SocketAddr = io.listen(Sock::new(0), ADDR).unwrap();
    let accept_sock = Sock::new(1 + CONNS);
    io.submit(
        Token::new(1),
        Op::Accept {
            listener: Sock::new(0),
            sock: accept_sock,
        },
    )
    .unwrap();
    let mut s3 = S3::new(s3_config(1, false));
    s3.start(&mut io);
    s3.head(&mut io, 1, "k", &Expect::default(), ONCE).unwrap();
    let mut out = Completions::new(16);
    let mut sent_resp = false;
    loop {
        io.tick(true, &mut out).unwrap();
        while let Some(c) = out.pop() {
            match c.token().get() {
                1 => io
                    .submit(
                        Token::new(2),
                        Op::Recv {
                            sock: accept_sock,
                            buf: BufId::new(0),
                            off: 0,
                            len: BUF,
                        },
                    )
                    .unwrap(),
                2 if !sent_resp => {
                    sent_resp = true;
                    io.buf(BufId::new(1))[..resp.len()].copy_from_slice(resp);
                    io.submit(
                        Token::new(3),
                        Op::Send {
                            sock: accept_sock,
                            buf: BufId::new(1),
                            off: 0,
                            len: resp.len() as u32,
                            zero_copy: false,
                        },
                    )
                    .unwrap();
                }
                2 | 3 => {}
                _ => {
                    let _: bool = s3.on_completion(&mut io, c);
                }
            }
        }
        if let Some(d) = s3.poll() {
            let Outcome::Report(rep) = d.outcome() else {
                panic!("expected report");
            };
            let End::Answered(ans) = rep.end() else {
                panic!("expected answered");
            };
            return ans;
        }
    }
}

#[test]
fn probe_malformed_object_lock_response_headers() {
    let bad_responses: [&[u8]; 4] = [
        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nx-amz-object-lock-mode: INVALID\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nx-amz-object-lock-mode: \r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nx-amz-object-lock-retain-until-date: 1969-12-31T23:59:59Z\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nx-amz-object-lock-legal-hold: MAYBE\r\n\r\n",
    ];
    for (idx, resp) in bad_responses.iter().enumerate() {
        let ans = send_canned_head_response(500 + idx as u64, resp);
        assert!(
            ans.malformed(),
            "response {idx} should mark Answer::malformed()"
        );
        assert_eq!(ans.object_lock_mode(), None);
        assert_eq!(ans.object_lock_retain_until(), None);
        assert_eq!(ans.object_lock_legal_hold(), None);
    }
}

#[test]
fn probe_server_xml_parser_comment_inside_leaf() {
    let mut w = lock_world(204);
    w.fill_tx(LEN, 1);
    let tok1 = next_token(&w);
    assert_eq!(
        drive_sealed(&mut w, |s3, io| {
            s3.put(io, tok1, "k", TX, LEN, &Put::default(), ONCE)
                .unwrap()
        })
        .status(),
        200
    );

    let xml_with_comment = b"<Retention><Mode><!-- x -->COMPLIANCE</Mode><RetainUntilDate>2030-01-01T00:00:00Z</RetainUntilDate></Retention>";
    w.io.buf(TX)[..xml_with_comment.len()].copy_from_slice(xml_with_comment);
    let tok_c = next_token(&w);
    let r_comment = drive_sealed(&mut w, |s3, io| {
        s3.put_object_retention(
            io,
            tok_c,
            "k",
            None,
            TX,
            xml_with_comment.len() as u32,
            false,
            ONCE,
        )
        .unwrap()
    });
    assert_eq!(
        r_comment.status(),
        200,
        "Server XML parser should accept valid XML comment inside <Mode> just like client parser"
    );
}
