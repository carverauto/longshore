// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

use super::*;
use longshore_http_client::head::parse_request;

/// The examples of the S3 documentation, "Signature Calculations for the
/// Authorization Header: Transferring Payload in a Single Chunk".
const DOC_SECRET: &str = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
const DOC_NOW: u64 = 1_369_353_600; // 2013-05-24T00:00:00Z
const EMPTY: &str = EMPTY_SHA256;

fn doc_auth(signed: &str, sig: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request,\
         SignedHeaders={signed},Signature={sig}"
    )
}

/// A head of `method target` with `headers`, as received.
fn head_text(method: &str, target: &str, headers: &[(&str, &str)]) -> Vec<u8> {
    let mut text = format!("{method} {target} HTTP/1.1\r\n");
    for (n, v) in headers {
        text += &format!("{n}: {v}\r\n");
    }
    text += "\r\n";
    text.into_bytes()
}

/// Verify a received head as a server of us-east-1 and s3 would.
fn check(buf: &[u8], secret: &str, now: u64) -> Result<(), VerifyError> {
    let head = parse_request(buf, 8192).unwrap().unwrap();
    let received = Received::new(&head, buf);
    let claim = claim(&received)?;
    verify(&received, &claim, secret, "us-east-1", "s3", now)
}

#[test]
fn the_documentations_examples_verify() {
    let host = ("Host", "examplebucket.s3.amazonaws.com");
    let date = ("x-amz-date", "20130524T000000Z");
    let empty = ("x-amz-content-sha256", EMPTY);
    let get_object = doc_auth(
        "host;range;x-amz-content-sha256;x-amz-date",
        "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41",
    );
    let range = ("Range", "bytes=0-9");
    let get_auth = ("Authorization", get_object.as_str());
    let get = head_text("GET", "/test.txt", &[host, get_auth, range, empty, date]);
    assert_eq!(check(&get, DOC_SECRET, DOC_NOW), Ok(()));

    let put_object = doc_auth(
        "date;host;x-amz-content-sha256;x-amz-date;x-amz-storage-class",
        "98ad721746da40c64f1a55b78f14c238d841ea1380cd77a1b5971af0ece108bd",
    );
    let put = [
        host,
        ("Date", "Fri, 24 May 2013 00:00:00 GMT"),
        ("Authorization", put_object.as_str()),
        date,
        ("x-amz-storage-class", "REDUCED_REDUNDANCY"),
        (
            "x-amz-content-sha256",
            "44ce7dd67c959e0d3524ffac1771dfbba87d2b6b4b4e99e42034a8b803f8b072",
        ),
    ];
    // The `$` sent as it is or escaped, in either case: the same request.
    for target in [
        "/test$file.text",
        "/test%24file.text",
        "/test%24file%2etext",
    ] {
        let sent = head_text("PUT", target, &put);
        assert_eq!(check(&sent, DOC_SECRET, DOC_NOW), Ok(()), "{target}");
    }

    let query_signed = "host;x-amz-content-sha256;x-amz-date";
    for (target, sig) in [
        (
            "/?lifecycle",
            "fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543",
        ),
        (
            "/?max-keys=2&prefix=J",
            "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7",
        ),
        // The same, its parameters in the other order.
        (
            "/?prefix=J&max-keys=2",
            "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7",
        ),
    ] {
        let listed = doc_auth(query_signed, sig);
        let sent = head_text(
            "GET",
            target,
            &[host, date, empty, ("Authorization", listed.as_str())],
        );
        assert_eq!(check(&sent, DOC_SECRET, DOC_NOW), Ok(()), "{target}");
    }
}

/// The GET Object example, changed one way at a time.
fn get_object(edit: impl FnOnce(&mut Vec<(&'static str, String)>)) -> Vec<u8> {
    let mut headers: Vec<(&str, String)> = vec![
        ("Host", "examplebucket.s3.amazonaws.com".into()),
        (
            "Authorization",
            doc_auth(
                "host;range;x-amz-content-sha256;x-amz-date",
                "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41",
            ),
        ),
        ("Range", "bytes=0-9".into()),
        ("x-amz-content-sha256", EMPTY.into()),
        ("x-amz-date", "20130524T000000Z".into()),
    ];
    edit(&mut headers);
    let pairs: Vec<(&str, &str)> = headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
    head_text("GET", "/test.txt", &pairs)
}

fn set(h: &mut [(&'static str, String)], name: &str, value: &str) {
    h.iter_mut().find(|(n, _)| *n == name).unwrap().1 = value.into();
}

#[test]
fn a_changed_request_is_refused() {
    let at =
        |edit: fn(&mut Vec<(&'static str, String)>)| check(&get_object(edit), DOC_SECRET, DOC_NOW);
    assert_eq!(at(|_| ()), Ok(()));
    assert_eq!(
        at(|h| set(h, "Range", "bytes=0-10")),
        Err(VerifyError::Mismatch)
    );
    assert_eq!(
        at(|h| set(h, "Host", "other.s3.amazonaws.com")),
        Err(VerifyError::Mismatch)
    );
    // Whitespace a server strips is not part of the request.
    assert_eq!(at(|h| set(h, "Range", "bytes=0-9 \t")), Ok(()));
    // An unsigned header may change; a signed one may not be repeated.
    assert_eq!(at(|h| h.push(("x-amz-meta-a", "b".into()))), Ok(()));
    assert_eq!(
        at(|h| h.push(("Range", "bytes=0-1".into()))),
        Err(VerifyError::Mismatch)
    );
    assert_eq!(
        check(
            &get_object(|_| ()),
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEz",
            DOC_NOW
        ),
        Err(VerifyError::Mismatch)
    );
    let mut wrong = get_object(|_| ());
    let path = wrong.iter().position(|b| *b == b't').unwrap();
    wrong[path] = b'T';
    assert_eq!(
        check(&wrong, DOC_SECRET, DOC_NOW),
        Err(VerifyError::Mismatch)
    );
}

#[test]
fn the_date_is_within_the_window_and_on_the_credentials_day() {
    let ok = get_object(|_| ());
    for now in [DOC_NOW - 900, DOC_NOW, DOC_NOW + 900] {
        assert_eq!(check(&ok, DOC_SECRET, now), Ok(()), "{now}");
    }
    for now in [0, DOC_NOW - 901, DOC_NOW + 901, DOC_NOW + 20 * 60, u64::MAX] {
        assert_eq!(
            check(&ok, DOC_SECRET, now),
            Err(VerifyError::Stale),
            "{now}"
        );
    }
    let day = |d: &str| get_object(|h| set(h, "x-amz-date", d));
    assert_eq!(
        check(&day("20130525T000000Z"), DOC_SECRET, DOC_NOW + 86_400),
        Err(VerifyError::BadDate)
    );
    for bad in [
        "20130524T000000",
        "2013-05-24T00:00:00Z",
        "20130532T000000Z",
        "x",
    ] {
        assert_eq!(
            check(&day(bad), DOC_SECRET, DOC_NOW),
            Err(VerifyError::BadDate),
            "{bad}"
        );
    }
    let none = get_object(|h| h.retain(|(n, _)| *n != "x-amz-date"));
    assert_eq!(check(&none, DOC_SECRET, DOC_NOW), Err(VerifyError::BadDate));
    let twice = get_object(|h| h.push(("X-Amz-Date", "20130524T000000Z".into())));
    assert_eq!(
        check(&twice, DOC_SECRET, DOC_NOW),
        Err(VerifyError::Malformed)
    );
}

#[test]
fn the_payload_hash_is_one_a_signer_writes() {
    let payload = |v: &str| get_object(|h| set(h, "x-amz-content-sha256", v));
    for (value, want) in [
        ("UNSIGNED-PAYLOAD", VerifyError::Mismatch),
        (
            "E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855",
            VerifyError::Malformed,
        ),
        ("e3b0c442", VerifyError::Malformed),
        ("STREAMING-AWS4-HMAC-SHA256-PAYLOAD", VerifyError::NotServed),
        ("STREAMING-UNSIGNED-PAYLOAD-TRAILER", VerifyError::NotServed),
    ] {
        assert_eq!(
            check(&payload(value), DOC_SECRET, DOC_NOW),
            Err(want),
            "{value}"
        );
    }
    let none = get_object(|h| h.retain(|(n, _)| *n != "x-amz-content-sha256"));
    assert_eq!(
        check(&none, DOC_SECRET, DOC_NOW),
        Err(VerifyError::MissingHeader)
    );
    let chunked = get_object(|h| h.push(("Content-Encoding", "gzip, aws-chunked".into())));
    assert_eq!(
        check(&chunked, DOC_SECRET, DOC_NOW),
        Err(VerifyError::NotServed)
    );
}

#[test]
fn presigned_and_other_styles_are_not_served() {
    for target in [
        "/k?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Signature=00",
        "/k?x-amz-signature=00",
        "/k?AWSAccessKeyId=A&Signature=s&Expires=1",
    ] {
        let buf = head_text("GET", target, &[("Host", "h")]);
        assert_eq!(
            check(&buf, DOC_SECRET, DOC_NOW),
            Err(VerifyError::NotServed),
            "{target}"
        );
    }
    for auth in [
        "AWS AKIAIOSFODNN7EXAMPLE:frJIUN8DYpKDtOLCwo//yllqDzg=",
        "AWS4-ECDSA-P256-SHA256 Credential=x",
    ] {
        let buf = head_text("GET", "/k", &[("Host", "h"), ("Authorization", auth)]);
        assert_eq!(
            check(&buf, DOC_SECRET, DOC_NOW),
            Err(VerifyError::NotServed),
            "{auth}"
        );
    }
    assert_eq!(VerifyError::NotServed.status(), 501);
    assert_eq!(VerifyError::Mismatch.status(), 403);
}

#[test]
fn a_request_with_no_signature_is_unsigned() {
    let buf = head_text("GET", "/k", &[("Host", "h")]);
    assert_eq!(check(&buf, DOC_SECRET, DOC_NOW), Err(VerifyError::Unsigned));
    let auth = get_object(|h| h.push(("Authorization", "AWS4-HMAC-SHA256 x".into())));
    assert_eq!(
        check(&auth, DOC_SECRET, DOC_NOW),
        Err(VerifyError::Malformed),
        "twice"
    );
}

#[test]
fn the_scope_is_the_servers() {
    let buf = get_object(|_| ());
    let head = parse_request(&buf, 8192).unwrap().unwrap();
    let received = Received::new(&head, &buf);
    let c = claim(&received).unwrap();
    assert_eq!(c.access_key(), "AKIAIOSFODNN7EXAMPLE");
    assert_eq!(
        (c.region(), c.service(), c.date()),
        ("us-east-1", "s3", b"20130524")
    );
    let at =
        |region: &str, service: &str| verify(&received, &c, DOC_SECRET, region, service, DOC_NOW);
    assert_eq!(at("us-east-1", "s3"), Ok(()));
    assert_eq!(at("eu-west-1", "s3"), Err(VerifyError::WrongScope));
    assert_eq!(
        at("us-east-1", "s3-object-lambda"),
        Err(VerifyError::WrongScope)
    );
    assert_eq!(
        verify(&received, &c, &"k".repeat(129), "us-east-1", "s3", DOC_NOW),
        Err(VerifyError::TooLarge)
    );
}

#[test]
fn every_signed_header_is_present_and_host_is_signed() {
    let missing = get_object(|h| h.retain(|(n, _)| *n != "Range"));
    assert_eq!(
        check(&missing, DOC_SECRET, DOC_NOW),
        Err(VerifyError::MissingHeader)
    );
    let auth = doc_auth("range;x-amz-content-sha256;x-amz-date", &"0".repeat(64));
    let no_host = get_object(|h| set(h, "Authorization", &auth));
    assert_eq!(
        check(&no_host, DOC_SECRET, DOC_NOW),
        Err(VerifyError::MissingHeader)
    );
}

#[test]
fn the_constant_time_compare_compares_every_byte() {
    let a = [b'a'; 64];
    assert!(same(&a, &a));
    for at in [0, 1, 31, 62, 63] {
        let mut b = a;
        b[at] = b'b';
        assert!(!same(&a, &b), "{at}");
    }
}

#[test]
fn targets_are_recoded_once_and_bounded() {
    let mut uri = [0u8; URI_MAX];
    assert_eq!(
        canon::path(b"/a%20b/c+d~%7e", &mut uri),
        Ok("/a%20b/c%2Bd~~")
    );
    assert_eq!(
        canon::path(b"/%2541", &mut uri),
        Ok("/%2541"),
        "not decoded twice"
    );
    for bad in [&b"a"[..], b"", b"/%", b"/%4", b"/%zz", b"http://h/k"] {
        assert_eq!(
            canon::path(bad, &mut uri),
            Err(VerifyError::Malformed),
            "{bad:?}"
        );
    }
    let long = [b' '; URI_MAX / 3 + 1];
    let mut raw = vec![b'/'];
    raw.extend_from_slice(&long);
    assert_eq!(canon::path(&raw, &mut uri), Err(VerifyError::TooLarge));

    let mut text = [0u8; QUERY_TEXT_MAX];
    let mut pairs = [("", ""); QUERY_MAX];
    let n = canon::query(b"uploads&&a=1%2F2&b=x=y&c=", &mut text, &mut pairs).unwrap();
    assert_eq!(
        &pairs[..n],
        &[("uploads", ""), ("a", "1%2F2"), ("b", "x%3Dy"), ("c", "")]
    );
    let many = "a=1&".repeat(QUERY_MAX + 1);
    let mut again = [0u8; QUERY_TEXT_MAX];
    let mut more = [("", ""); QUERY_MAX];
    assert_eq!(
        canon::query(many.as_bytes(), &mut again, &mut more),
        Err(VerifyError::TooLarge)
    );
    let mut room = [0u8; QUERY_TEXT_MAX];
    let wide = format!("a={}", " ".repeat(QUERY_TEXT_MAX / 3 + 1));
    assert_eq!(
        canon::query(wide.as_bytes(), &mut room, &mut more),
        Err(VerifyError::TooLarge)
    );
}
