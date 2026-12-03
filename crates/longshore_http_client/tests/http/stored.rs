// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! An object stored into the in-tree server at once, as someone else's
//! PUT would store it: served as an object a request stored is, under
//! the entity tag the store gave back; and refused, with nothing
//! changed, where a PUT would find no room.

#[cfg(test)]
mod common;
use common::*;

/// The longest request target the server keeps.
const TARGET_MAX: usize = 256;

/// What a response says of an object, and the body it brought.
#[derive(Debug, PartialEq, Eq)]
struct Answer {
    status: u16,
    content_length: Option<u64>,
    etag: Option<Vec<u8>>,
    body: Vec<u8>,
}

/// `len` bytes, none of them zero, which is what `answer` leaves where
/// no answer wrote; told apart from others by `salt`.
fn bytes(len: usize, salt: u8) -> Vec<u8> {
    (0..len)
        .map(|i| 1 + ((i + usize::from(salt)) % 251) as u8)
        .collect()
}

/// One request for `target` with `headers`, start to finish.
#[cfg(test)]
fn answer(w: &mut World, method: &str, target: &str, headers: &[(&str, &[u8])]) -> Answer {
    let req = Request::new(method, target, "objects.test", 0, ADDR)
        .with_headers(headers)
        .with_response_buf(Some(RX));
    w.io.buf(RX).fill(0);
    let n = w.done.len();
    w.client.start(&mut w.io, 700 + n as u64, &req).unwrap();
    w.run_until_done(n + 1);
    let r = w.done[n].result().expect("a response");
    Answer {
        status: r.status(),
        content_length: w.client.content_length(r.conn()),
        etag: header(w, r.conn(), "etag"),
        body: w.io.buf(RX)[..r.body_len() as usize].to_vec(),
    }
}

/// A header of the last response `conn` served.
fn header(w: &mut World, conn: u32, name: &str) -> Option<Vec<u8>> {
    w.client.header(&mut w.io, conn, name).map(<[u8]>::to_vec)
}

/// What a GET or a HEAD of the object `object`, whose tag is `tag`, is
/// answered with.
fn served(method: &str, object: &[u8], tag: &[u8]) -> Answer {
    Answer {
        status: 200,
        content_length: Some(object.len() as u64),
        etag: Some(tag.to_vec()),
        body: if method == "GET" {
            object.to_vec()
        } else {
            Vec::new()
        },
    }
}

/// Store `object` at `target`, and the tag the store gave back.
#[cfg(test)]
fn store(w: &mut World, target: &str, object: &[u8]) -> Vec<u8> {
    let tag = w.server.store_object(target, object).map(<[u8]>::to_vec);
    tag.expect("room for the object")
}

#[test]
fn a_stored_object_is_served_by_its_bytes_and_the_entity_tag_it_was_given() {
    let mut w = world(31, Faults::default());
    let object = bytes(500, 0);
    let tag = store(&mut w, "/s", &object);
    assert_eq!(w.server.object("/s"), Some(&object[..]));
    assert_eq!(w.server.object_len("/s"), Some(500));
    for method in ["GET", "HEAD"] {
        let got = answer(&mut w, method, "/s", &[]);
        assert_eq!(got, served(method, &object, &tag), "{method}");
    }
    // Named by its tag, it is served; by another, refused.
    let named = answer(&mut w, "GET", "/s", &[("if-match", &tag)]);
    assert_eq!(named, served("GET", &object, &tag));
    let other = answer(&mut w, "GET", "/s", &[("if-match", b"\"other\"")]);
    assert_eq!(other.status, 412);
    // Nothing else is there.
    assert_eq!(w.server.object("/t"), None);
    assert_eq!(answer(&mut w, "GET", "/t", &[]).status, 404);
}

#[test]
fn the_entity_tag_is_the_one_a_put_of_the_same_bytes_is_given() {
    let mut w = world(32, Faults::default());
    let object = bytes(700, 3);
    let tag = store(&mut w, "/s", &object);
    assert_eq!(store(&mut w, "/again", &object), tag, "the same bytes");
    w.io.buf(TX)[..object.len()].copy_from_slice(&object);
    ok(200, 0)(w.request("PUT", "/put", Some(700)));
    let put = answer(&mut w, "HEAD", "/put", &[]);
    assert_eq!(put.etag.as_deref(), Some(&tag[..]), "a PUT's");
    // Other bytes, of the same length or not, another: the fourth slot
    // takes each in turn.
    assert_ne!(store(&mut w, "/b", &bytes(700, 4)), tag);
    assert_ne!(store(&mut w, "/b", &object[..699]), tag);
}

#[test]
fn storing_again_replaces_the_object_under_a_new_entity_tag() {
    let mut w = world(33, Faults::default());
    let (first, second) = (bytes(400, 0), bytes(300, 9));
    let old = store(&mut w, "/s", &first);
    let new = store(&mut w, "/s", &second);
    assert_ne!(new, old);
    assert_eq!(w.server.object("/s"), Some(&second[..]));
    assert_eq!(w.server.object_len("/s"), Some(300));
    assert_eq!(
        answer(&mut w, "GET", "/s", &[]),
        served("GET", &second, &new)
    );
    // A request that names the object it knew is refused.
    let stale = answer(&mut w, "GET", "/s", &[("if-match", &old)]);
    assert_eq!(stale.status, 412);
    // S3's document of the refusal, and nothing of the object.
    let doc = String::from_utf8_lossy(&stale.body).into_owned();
    assert!(doc.contains("<Code>PreconditionFailed</Code>"), "{doc}");
    let fresh = answer(&mut w, "GET", "/s", &[("if-match", &new)]);
    assert_eq!(fresh, served("GET", &second, &new));
    // The first bytes again are the first tag again.
    assert_eq!(store(&mut w, "/s", &first), old);
    assert_eq!(w.server.object("/s"), Some(&first[..]));
    // A replacement took no slot of its own: three more fit beside it.
    for target in ["/a", "/b", "/c"] {
        let _: Vec<u8> = store(&mut w, target, &first);
    }
    assert_eq!(w.server.store_object("/d", &first), None);
}

#[test]
fn an_object_that_does_not_fit_one_buffer_is_not_stored() {
    let mut w = world(34, Faults::default());
    let most = bytes(BUF as usize, 1);
    assert_eq!(
        w.server.store_object("/big", &bytes(BUF as usize + 1, 1)),
        None
    );
    assert_eq!(
        (w.server.object("/big"), w.server.object_len("/big")),
        (None, None)
    );
    let tag = store(&mut w, "/big", &most);
    assert_eq!(w.server.object_len("/big"), Some(BUF));
    // Nor is one in place of an object that is there: that one stays.
    assert_eq!(
        w.server.store_object("/big", &bytes(BUF as usize + 1, 2)),
        None
    );
    assert_eq!(w.server.object("/big"), Some(&most[..]));
    let got = answer(&mut w, "HEAD", "/big", &[]);
    assert_eq!(got, served("HEAD", &most, &tag));
}

#[test]
fn an_object_whose_target_is_too_long_is_not_stored() {
    let mut w = world(35, Faults::default());
    let object = bytes(10, 0);
    let longest = format!("/{}", "k".repeat(TARGET_MAX - 1));
    let longer = format!("/{}", "k".repeat(TARGET_MAX));
    assert_eq!(w.server.store_object(&longer, &object), None);
    assert_eq!(w.server.object(&longer), None);
    let _: Vec<u8> = store(&mut w, &longest, &object);
    assert_eq!(w.server.object(&longest), Some(&object[..]));
    // Every other slot is still free.
    for target in ["/a", "/b", "/c"] {
        let _: Vec<u8> = store(&mut w, target, &object);
    }
}

#[test]
fn with_every_slot_holding_another_object_nothing_is_stored_or_changed() {
    let mut w = world(36, Faults::default());
    let targets = ["/a", "/b", "/c", "/d"];
    let objects: Vec<Vec<u8>> = (0..4).map(|salt| bytes(100 + salt, salt as u8)).collect();
    let tags: Vec<Vec<u8>> = targets
        .iter()
        .zip(&objects)
        .map(|(target, object)| store(&mut w, target, object))
        .collect();
    assert_eq!(w.server.store_object("/e", &bytes(10, 7)), None);
    assert_eq!(w.server.object("/e"), None);
    for ((target, object), tag) in targets.iter().zip(&objects).zip(&tags) {
        assert_eq!(w.server.object(target), Some(&object[..]), "{target}");
        let got = answer(&mut w, "GET", target, &[]);
        assert_eq!(got, served("GET", object, tag), "{target}");
    }
    // One of them can still be replaced.
    let _: Vec<u8> = store(&mut w, "/b", &bytes(10, 7));
    assert_eq!(w.server.object("/b"), Some(&bytes(10, 7)[..]));
}

/// A CRC-64/NVME as S3 carries it, made up of the bytes' length and
/// first byte: twelve base64 characters.
fn crc64(object: &[u8]) -> [u8; 12] {
    let mut sum = *b"AAAAAAAAAAA=";
    sum[0] = b'A' + (object.len() % 26) as u8;
    sum[1] = b'A' + object.first().map_or(0, |b| b % 26);
    sum
}

/// A CRC-32C as Google Cloud Storage carries it, made up the same way:
/// eight base64 characters, then four zero bytes.
fn crc32c(object: &[u8]) -> [u8; 12] {
    let mut sum = [0; 12];
    sum[..8].copy_from_slice(b"AAAAAAA=");
    sum[0] = b'A' + (object.len() % 26) as u8;
    sum
}

/// As `world`, with a server that keeps each object's checksum by `sum`.
#[cfg(test)]
fn checked(seed: u64, sum: server::ChecksumFn) -> World {
    let mut io = SimIo::new(LIMITS, seed, Faults::default());
    let cfg = server::ServerConfig::builder(Sock::new(0), CONNS, 1 + CONNS, CONNS, BUF, 2 << 40)
        .head_max(HEAD_MAX)
        .objects_max(4)
        .checksum(sum)
        .build()
        .unwrap();
    let mut server = Server::new(cfg);
    let _: SocketAddr = server.start(&mut io, ADDR).unwrap();
    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
        .unwrap();
    World {
        io,
        client: Client::new(client_cfg()),
        server,
        out: Completions::new(16),
        done: Vec::with_capacity(64),
    }
}

/// The checksum header `name` of the answer to `method` of `target`,
/// asked for with `x-amz-checksum-mode` or not.
#[cfg(test)]
fn checksum(w: &mut World, method: &str, target: &str, asked: bool, name: &str) -> Option<Vec<u8>> {
    let mode = [("x-amz-checksum-mode", &b"ENABLED"[..])];
    let headers: &[(&str, &[u8])] = if asked { &mode } else { &[] };
    let got = answer(w, method, target, headers);
    assert_eq!(got.status, 200, "{method} {target}");
    let conn = w
        .done
        .last()
        .expect("an answer")
        .result()
        .expect("a response")
        .conn();
    header(w, conn, name)
}

#[test]
fn a_stored_object_s_checksum_is_served_when_it_is_asked_for() {
    let mut w = checked(37, crc64);
    let name = "x-amz-checksum-crc64nvme";
    let (object, other) = (bytes(500, 0), bytes(77, 5));
    let _: Vec<u8> = store(&mut w, "/s", &object);
    for method in ["GET", "HEAD"] {
        let asked = checksum(&mut w, method, "/s", true, name);
        assert_eq!(asked, Some(crc64(&object).to_vec()), "{method}");
        assert_eq!(
            checksum(&mut w, method, "/s", false, name),
            None,
            "{method}"
        );
    }
    // Replaced, the object has the checksum of its new bytes.
    assert_ne!(crc64(&other), crc64(&object));
    let _: Vec<u8> = store(&mut w, "/s", &other);
    let asked = checksum(&mut w, "GET", "/s", true, name);
    assert_eq!(asked, Some(crc64(&other).to_vec()));
    // Without a checksum function, none is kept to serve.
    let mut plain = world(38, Faults::default());
    let _: Vec<u8> = store(&mut plain, "/s", &object);
    assert_eq!(checksum(&mut plain, "GET", "/s", true, name), None);
}

#[test]
fn a_stored_object_s_crc32c_is_served_unasked_as_google_cloud_storage_does() {
    let mut w = checked(39, crc32c);
    let object = bytes(500, 0);
    let _: Vec<u8> = store(&mut w, "/s", &object);
    let mut want = b"crc32c=".to_vec();
    want.extend_from_slice(&crc32c(&object)[..8]);
    for asked in [false, true] {
        let got = checksum(&mut w, "GET", "/s", asked, "x-goog-hash");
        assert_eq!(got.as_deref(), Some(&want[..]), "asked: {asked}");
    }
}
