// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Client integration tests on the portable POSIX backend (`kqueue` on macOS,
//! `epoll` on Linux).

#[cfg(test)]
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod loopback;

#[cfg(test)]
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod dropped_fetch;

#[cfg(test)]
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod dropped_stream;

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn client_stores_and_fetches_over_loopback_on_portable_backend() {
    use longshore_common::io::{Limits, Sock};
    use longshore_http_client::server;
    use loopback::ServerThread;

    const SIZE: u32 = 64 * 1024;
    const CONNS: u32 = 2;

    let server = ServerThread::start(
        Limits::BASE
            .with_sockets_max(1 + CONNS)
            .with_buffers(2 * CONNS)
            .with_buffer_size(SIZE)
            .with_ops_max(CONNS * 3 + 3),
        server::ServerConfig::builder(Sock::new(0), CONNS, 1, 0, SIZE, 2 << 40)
            .head_max(4096)
            .objects_max(4)
            .build()
            .unwrap(),
    );

    let b = server.builder(CONNS, SIZE).buffers(2).operations(4);

    let client = b.build().expect("client build on portable backend");

    let payload: Vec<u8> = (0..16_384u32)
        .map(|i| ((i * 31 + 7) & 0xff) as u8)
        .collect();

    let mut body = client.buffer_blocking();
    body.as_mut_slice()[..payload.len()].copy_from_slice(&payload);
    let (stored, body) = client.store("portable-obj", body, payload.len()).wait();
    assert_eq!(stored, Ok(()), "store failed");

    let (fetched, body) = client.fetch("portable-obj", body).wait();
    assert_eq!(fetched, Ok(Some(payload.len())), "fetch failed");
    assert_eq!(&body.as_slice()[..payload.len()], payload.as_slice());

    drop(body);
    assert_eq!(client.erase("portable-obj").wait(), Ok(()));
    let (gone, _body) = client
        .fetch("portable-obj", client.buffer_blocking())
        .wait();
    assert_eq!(gone, Ok(None));

    drop(client);
    server.stop();
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn ip_literal_host_connects_without_address_or_dns() {
    use longshore_common::io::{Limits, Sock};
    use longshore_http_client::server;
    use loopback::ServerThread;

    const SIZE: u32 = 16 * 1024;
    const CONNS: u32 = 2;

    let server = ServerThread::start(
        Limits::BASE
            .with_sockets_max(1 + CONNS)
            .with_buffers(2 * CONNS)
            .with_buffer_size(SIZE)
            .with_ops_max(CONNS * 3 + 3),
        server::ServerConfig::builder(Sock::new(0), CONNS, 1, 0, SIZE, 2 << 40)
            .head_max(4096)
            .objects_max(4)
            .build()
            .unwrap(),
    );

    // Clear the fixed address and pass an IPv4 literal host: connects straight
    // without touching DNS or `/etc/resolv.conf`.
    let client = server
        .builder(CONNS, SIZE)
        .host("127.0.0.1")
        .address(None)
        .buffers(2)
        .operations(4)
        .build()
        .expect("client build with IP literal host");

    let mut body = client.buffer_blocking();
    body.as_mut_slice()[..5].copy_from_slice(b"hello");
    let (stored, body) = client.store("src", body, 5).wait();
    assert_eq!(stored, Ok(()));
    // An IP address names no bucket, so a copy needs `bucket_in_path`.
    assert_eq!(
        client.copy("src", "dst").wait(),
        Err(longshore_s3::client::Error::BadKey)
    );
    let (fetched, body) = client.fetch("src", body).wait();
    assert_eq!(fetched, Ok(Some(5)));
    assert_eq!(&body.as_slice()[..5], b"hello");

    drop(body);
    drop(client);
    server.stop();
}

/// Accept one connection on `listener`, read one request head, send
/// `response` and give back the head.
#[cfg(test)]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn answer_once(
    listener: std::net::TcpListener,
    response: &'static [u8],
) -> std::thread::JoinHandle<String> {
    use std::io::{Read, Write};
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).expect("read request head");
            head.push(byte[0]);
        }
        stream.write_all(response).expect("answer");
        String::from_utf8(head).expect("UTF-8 head")
    })
}

/// The values of every header called `name` in a request head.
#[cfg(test)]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn header_values(head: &str, name: &str) -> Vec<String> {
    head.lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim().to_string())
        .collect()
}

#[cfg(test)]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn literal_client(host: &str, port: u16) -> longshore_s3::client::Client {
    longshore_s3::client::Builder::new(
        host,
        "us-test-1",
        longshore_s3::creds::Credentials::new("AKIDEXAMPLE", "secret").unwrap(),
    )
    .port(port)
    .bucket_in_path(Some("horizon".into()))
    .connections(1)
    .buffers(1)
    .operations(1)
    .streams(0)
    .portable(true)
    .build()
    .expect("client build with an IP literal host")
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn ipv6_literal_hosts_connect_directly_with_a_bracketed_host_header() {
    // RFC 9110 section 7.2 and RFC 3986 section 3.2.2: the Host field is
    // the authority, an IPv6 literal inside square brackets followed by
    // the port when it is not the scheme's default.
    for host in ["::1", "[::1]"] {
        let Ok(listener) = std::net::TcpListener::bind("[::1]:0") else {
            eprintln!("skipped: no IPv6 loopback");
            return;
        };
        let port = listener.local_addr().unwrap().port();
        let peer = answer_once(
            listener,
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let client = literal_client(host, port);
        assert_eq!(client.stat("k").wait(), Ok(None), "{host:?}");
        let head = peer.join().expect("peer");
        assert_eq!(
            header_values(&head, "host"),
            [format!("[::1]:{port}")],
            "{host:?}"
        );
        drop(client);
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_copy_on_an_ip_literal_host_names_the_path_bucket_as_its_source() {
    // Amazon S3 CopyObject: the source is `x-amz-copy-source: /bucket/key`,
    // here the bucket given in the path, never one read from the address.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();
    let peer = answer_once(
        listener,
        b"HTTP/1.1 200 OK\r\nContent-Length: 51\r\nConnection: close\r\n\r\n<CopyObjectResult><ETag>x</ETag></CopyObjectResult>",
    );
    let client = literal_client("127.0.0.1", port);
    assert_eq!(client.copy("src", "dst").wait(), Ok(true));
    let head = peer.join().expect("peer");
    assert_eq!(header_values(&head, "x-amz-copy-source"), ["/horizon/src"]);
    assert!(head.starts_with("PUT /horizon/dst "), "{head}");
    drop(client);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn request_timeout_and_attempts_max_bound_stalled_requests() {
    use longshore_s3::client::{Builder, Error};
    use longshore_s3::creds::Credentials;
    use longshore_s3::s3::Fatal;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};

    const TIMEOUT: Duration = Duration::from_millis(150);

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    listener
        .set_nonblocking(true)
        .expect("non-blocking listener");
    let port = listener.local_addr().unwrap().port();
    let (connections, stop) = (
        Arc::new(AtomicU32::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let peer = {
        let (connections, stop) = (connections.clone(), stop.clone());
        // Accepts every connection, never answers and closes none until
        // the operation has ended, so only the client's own limits end it.
        std::thread::spawn(move || {
            let mut held = Vec::new();
            while !stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _: u32 = connections.fetch_add(1, Ordering::AcqRel);
                        held.push(stream);
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(2)),
                }
            }
        })
    };

    let client = Builder::new(
        "127.0.0.1",
        "us-test-1",
        Credentials::new("AKIDEXAMPLE", "secret").unwrap(),
    )
    .port(port)
    .bucket_in_path(Some("horizon".into()))
    .connections(1)
    .buffers(1)
    .operations(1)
    .streams(0)
    .request_timeout(TIMEOUT)
    .attempts_max(1)
    .backoff(Duration::from_millis(50))
    .backoff_max(Duration::from_millis(100))
    .portable(true)
    .build()
    .expect("client build");

    let (done, result) = mpsc::channel();
    let start = Instant::now();
    let asker = client.clone();
    let requester = std::thread::spawn(move || {
        let _: Option<()> = done.send(asker.stat("stalled").wait()).ok();
    });
    // With the default 60 s timeout this would not end before the watchdog.
    let res = result.recv_timeout(Duration::from_secs(10));
    let elapsed = start.elapsed();
    stop.store(true, Ordering::Release);
    peer.join().expect("peer thread");
    requester.join().expect("requester thread");

    let res = res.expect("the request timeout ended the operation");
    assert_eq!(res, Err(Error::Store(Fatal::RetriesExhausted)));
    assert!(elapsed >= TIMEOUT, "ended before the timeout: {elapsed:?}");
    assert_eq!(
        connections.load(Ordering::Acquire),
        1,
        "one attempt, one connection"
    );
    drop(client);
}

#[cfg(target_os = "macos")]
#[test]
fn pinning_threads_to_cores_is_refused_on_macos() {
    use longshore_s3::client::{BuildError, Builder};
    use longshore_s3::creds::Credentials;

    let b = Builder::new(
        "bucket.s3.example.com",
        "us-east-1",
        Credentials::new("AKIDEXAMPLE", "secret").unwrap(),
    )
    .nameservers(vec!["192.0.2.53:53".parse().unwrap()])
    .pin(Some((0, 1)));
    assert!(matches!(b.build(), Err(BuildError::Setting(_))));
}
