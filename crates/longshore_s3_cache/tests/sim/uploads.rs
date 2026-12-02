// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Multipart uploads through the cache: one in whole blocks kept part by
//! part and read back as hits, and those whose parts cannot be the
//! object's blocks (a part short of a block, more parts than the cache
//! keeps), an abort and an upload left too long, whose parts are let go
//! of. Each step is a client of its own.

use crate::front::{body, call, get, Front, Plan, BLOCK};
use crate::writes::{ask, etag_of, exchange, ok_head};

/// The head of the 200 a part is answered with, as the origin gives it:
/// its ETag of 18 bytes, then the length.
const STORED: usize =
    "HTTP/1.1 200 OK\r\nETag: \"0123456789abcdef\"\r\nContent-Length: 0\r\n\r\n".len();

/// The id in an answer to the beginning of an upload.
fn upload_id(doc: &[u8]) -> String {
    let doc = String::from_utf8(doc.to_vec()).unwrap();
    let from = doc.find("<UploadId>").expect("an upload id") + "<UploadId>".len();
    let to = doc.find("</UploadId>").unwrap();
    doc[from..to].to_string()
}

/// A front with room to keep an upload, the upload of `key` begun by
/// client 0: its id.
fn begun(f: &mut Front, key: &str) -> String {
    let (head, doc) = ask(f, 0, &call("POST", &format!("{key}?uploads"), "", b""));
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    let doc_text = String::from_utf8(doc.clone()).unwrap();
    assert!(doc_text.contains(&format!("<Bucket>bucket</Bucket><Key>{key}</Key>")));
    upload_id(&doc)
}

/// Client `i` stores `bytes` as part `n` of upload `id` of `key`: the
/// part's ETag.
fn part(f: &mut Front, i: usize, (key, id): (&str, &str), n: u32, bytes: &[u8]) -> String {
    let target = format!("{key}?partNumber={n}&uploadId={id}");
    let (head, _) = exchange(f, i, &call("PUT", &target, "", bytes), STORED);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    etag_of(&head)
}

/// Client `i` completes upload `id` of `key` with `parts`, as numbers
/// and ETags: the answer's head and document.
fn complete(
    f: &mut Front,
    i: usize,
    (key, id): (&str, &str),
    parts: &[(u32, &str)],
) -> (String, String) {
    let mut doc = String::from("<CompleteMultipartUpload>");
    for (n, etag) in parts {
        let escaped = etag.replace('"', "&quot;");
        doc += &format!("<Part><PartNumber>{n}</PartNumber><ETag>{escaped}</ETag></Part>");
    }
    doc += "</CompleteMultipartUpload>";
    let target = format!("{key}?uploadId={id}");
    let (head, got) = ask(f, i, &call("POST", &target, "", doc.as_bytes()));
    (head, String::from_utf8(got).unwrap())
}

/// A front of `peers` clients and a store of eight chunks.
fn front(peers: u32) -> Front {
    Front::new(Plan::new(peers, 8))
}

#[test]
fn an_upload_in_whole_blocks_is_read_back_as_hits_of_every_block() {
    let mut f = front(6);
    let id = begun(&mut f, "obj");
    let parts = [
        body(1, BLOCK as usize),
        body(2, BLOCK as usize),
        body(3, 100),
    ];
    let tags: Vec<String> = (0..3)
        .map(|n| part(&mut f, n + 1, ("obj", &id), n as u32 + 1, &parts[n]))
        .collect();
    assert_eq!(f.cache.counts().parts_kept(), 3);
    let listed: Vec<(u32, &str)> = (0..3).map(|n| (n as u32 + 1, tags[n].as_str())).collect();
    let (head, doc) = complete(&mut f, 4, ("obj", &id), &listed);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert!(
        doc.contains("<CompleteMultipartUploadResult><Bucket>bucket</Bucket><Key>obj</Key><ETag>"),
        "{doc}"
    );
    let whole = parts.concat();
    assert_eq!(f.server.object("/obj"), Some(&whole[..]));
    let asked = f.server.requests();
    let etag = f
        .cache
        .store()
        .known(longshore_s3_cache::store::Path::new(0, b"obj"))
        .unwrap()
        .etag()
        .to_vec();
    let want = ok_head(whole.len(), core::str::from_utf8(&etag).unwrap());
    let (got_head, got) = exchange(&mut f, 5, &get("obj", ""), want.len() + whole.len());
    assert_eq!((got_head, got), (want, whole));
    assert_eq!(
        f.server.requests(),
        asked + 1,
        "nothing of the origin but the HEAD that describes the object"
    );
    let counts = f.cache.counts();
    assert_eq!(
        (counts.memory_hits(), counts.misses(), counts.writes_kept()),
        (3, 0, 1)
    );
    assert!(f.let_go(&["obj"]), "every chunk free again");
}

#[test]
fn an_upload_with_a_part_short_of_a_block_is_answered_and_forgotten() {
    let mut f = front(5);
    let id = begun(&mut f, "obj");
    let parts = [body(1, 100), body(2, 50)];
    let tags: Vec<String> = (0..2)
        .map(|n| part(&mut f, n + 1, ("obj", &id), n as u32 + 1, &parts[n]))
        .collect();
    let (head, _) = complete(&mut f, 3, ("obj", &id), &[(1, &tags[0]), (2, &tags[1])]);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert_eq!(f.cache.store().paths(), 0, "not kept: forgotten");
    assert_eq!(f.cache.counts().writes_forgotten(), 1);
    assert!(f.let_go(&[]), "the parts let go of");
    let (_, got) = ask(&mut f, 4, &get("obj", ""));
    assert_eq!(got, parts.concat(), "filled from the origin");
    assert_eq!(f.cache.counts().misses(), 1);
}

#[test]
fn a_part_past_the_room_spoils_its_upload() {
    let mut f = front(7);
    let id = begun(&mut f, "obj");
    let parts: Vec<Vec<u8>> = (1..=5).map(|n| body(n, 100)).collect();
    let tags: Vec<String> = (0..5)
        .map(|n| part(&mut f, n + 1, ("obj", &id), n as u32 + 1, &parts[n]))
        .collect();
    assert_eq!(f.cache.counts().parts_kept(), 4, "four places an upload");
    assert!(f.let_go(&[]), "the fifth spoiled it: none is kept");
    let listed: Vec<(u32, &str)> = (0..5).map(|n| (n as u32 + 1, tags[n].as_str())).collect();
    let (head, _) = complete(&mut f, 6, ("obj", &id), &listed);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert_eq!(f.cache.store().paths(), 0);
}

#[test]
fn an_abort_lets_go_of_the_parts() {
    let mut f = front(3);
    let id = begun(&mut f, "obj");
    let _: String = part(&mut f, 1, ("obj", &id), 1, &body(1, BLOCK as usize));
    assert!(!f.let_go(&[]), "the part is kept");
    let abort = call("DELETE", &format!("obj?uploadId={id}"), "", b"");
    let (head, _) = ask(&mut f, 2, &abort);
    // The origin's answer, as it gave it.
    assert_eq!(head, "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
    assert!(f.let_go(&[]), "let go of");
    assert_eq!(f.server.uploads_in_progress(), 0);
}

#[test]
fn an_upload_left_too_long_lets_go_of_its_parts_and_is_not_kept() {
    let mut plan = Plan::new(5, 8);
    // Longer than a step of the test, which waits a second for an answer.
    plan.upload_ns = 3_000_000_000;
    let mut f = Front::new(plan);
    let id = begun(&mut f, "obj");
    let parts = [body(1, BLOCK as usize), body(2, 10)];
    let first = part(&mut f, 1, ("obj", &id), 1, &parts[0]);
    assert!(!f.let_go(&[]), "the part is kept");
    f.wait(4_000_000_000);
    assert_eq!(f.cache.counts().uploads_dropped(), 1);
    assert!(f.let_go(&[]), "let go of at the bound");
    let second = part(&mut f, 2, ("obj", &id), 2, &parts[1]);
    let (head, _) = complete(&mut f, 3, ("obj", &id), &[(1, &first), (2, &second)]);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert_eq!(f.cache.store().paths(), 0, "forgotten");
    let (_, got) = ask(&mut f, 4, &get("obj", ""));
    assert_eq!(got, parts.concat());
}
