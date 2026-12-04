// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a request names, call by call as S3's SDKs send them; and, by
//! property, that a key encoded as SigV4 encodes it decodes back.

use super::{Kind, Method, Request, RequestError};
use hegel::generators as gs;
use hegel::TestCase;
use longshore_http_client::head::parse_request;
use longshore_s3::sigv4::uri_encode;

/// The buckets the tests know: `photos` is origin 1, `my.logs` origin 2.
fn origins(bucket: &[u8]) -> Option<u16> {
    match bucket {
        b"photos" => Some(1),
        b"my.logs" => Some(2),
        _ => None,
    }
}

/// What `METHOD target` with `headers` names, and its key.
fn read_with(
    method: &str,
    target: &str,
    headers: &str,
    room: usize,
) -> Result<(Request, String), RequestError> {
    let head = format!("{method} {target} HTTP/1.1\r\n{headers}\r\n");
    let buf = head.as_bytes();
    let parsed = parse_request(buf, 4096).unwrap().unwrap();
    let mut key = vec![0u8; room];
    let request = Request::read(&parsed, buf, origins, &mut key)?;
    let key = String::from_utf8(key[..request.target.key_len].to_vec()).unwrap();
    Ok((request, key))
}

pub(super) fn read(method: &str, target: &str) -> Result<(Request, String), RequestError> {
    read_with(method, target, "Host: s3.example.com\r\n", 1024)
}

pub(super) fn kind(method: &str, target: &str) -> Result<Kind, RequestError> {
    read(method, target).map(|(r, _)| r.kind)
}

#[test]
fn methods_are_told_by_their_exact_names() {
    assert_eq!(Method::of(b"GET"), Method::Get);
    assert_eq!(Method::of(b"HEAD"), Method::Head);
    assert_eq!(Method::of(b"PUT"), Method::Put);
    assert_eq!(Method::of(b"DELETE"), Method::Delete);
    assert_eq!(Method::of(b"POST"), Method::Post);
    assert_eq!(Method::of(b"get"), Method::Other);
    assert_eq!(Method::of(b"PATCH"), Method::Other);
}

#[test]
fn a_path_style_target_names_its_bucket_and_key() {
    let (r, key) = read("GET", "/photos/a/b%20c.jpg").unwrap();
    assert_eq!(
        (r.method, r.kind, r.target.origin),
        (Method::Get, Kind::GetObject, 1)
    );
    assert_eq!(key, "a/b c.jpg");
    assert_eq!(r.upload, None);
}

#[test]
fn a_virtual_hosted_target_names_its_bucket_by_the_host() {
    let host = "Host: photos.s3.example.com:9000\r\n";
    let (r, key) = read_with("GET", "/a/b", host, 64).unwrap();
    assert_eq!(
        (r.kind, r.target.origin, key.as_str()),
        (Kind::GetObject, 1, "a/b")
    );
    // In any case, and with dots in the bucket's name.
    let upper = "Host: PHOTOS.s3.example.com\r\n";
    assert_eq!(
        read_with("HEAD", "/k", upper, 64).unwrap().0.kind,
        Kind::HeadObject
    );
    let dotted = "Host: my.logs.s3.example.com\r\n";
    let (logs, day) = read_with("GET", "/day/1", dotted, 64).unwrap();
    assert_eq!((logs.target.origin, day.as_str()), (2, "day/1"));
}

#[test]
fn a_host_that_names_no_bucket_leaves_the_path_to_name_it() {
    for host in ["localhost:9000", "127.0.0.1:9000", "[::1]:9000", "photos"] {
        let header = format!("Host: {host}\r\n");
        let (r, key) = read_with("GET", "/photos/k", &header, 64).unwrap();
        assert_eq!((r.target.origin, key.as_str()), (1, "k"), "{host}");
    }
    let (r, key) = read_with("GET", "/photos/k", "", 64).unwrap();
    assert_eq!((r.target.origin, key.as_str()), (1, "k"));
}

#[test]
fn a_bucket_nobody_knows_is_named_by_nothing() {
    assert_eq!(read("GET", "/videos/k"), Err(RequestError::NoBucket));
    assert_eq!(read("GET", "/"), Err(RequestError::NoBucket));
    assert_eq!(read("GET", "//k"), Err(RequestError::NoBucket));
}

#[test]
fn a_target_that_is_not_a_path_is_refused() {
    assert_eq!(
        read("GET", "http://s3/photos/k"),
        Err(RequestError::BadTarget)
    );
    assert_eq!(read("OPTIONS", "*"), Err(RequestError::BadTarget));
}

#[test]
fn reads_of_a_version_a_part_or_with_overrides_are_reads_not_kept() {
    assert_eq!(kind("GET", "/photos/k?x-id=GetObject"), Ok(Kind::GetObject));
    assert_eq!(kind("HEAD", "/photos/k"), Ok(Kind::HeadObject));
    let plain = read_with("GET", "/photos/k", "", 64).unwrap().0;
    assert!(!plain.uncached);
    for query in ["versionId=3", "partNumber=2", "response-content-type=t"] {
        for (method, read) in [("GET", Kind::GetObject), ("HEAD", Kind::HeadObject)] {
            let target = format!("/photos/k?{query}");
            let (request, _) = read_with(method, &target, "", 64).unwrap();
            assert_eq!(
                (request.kind, request.uncached),
                (read, true),
                "{method} {query}"
            );
        }
    }
    // With a customer's key, or on another's account: the origin's to weigh.
    for header in [
        "x-amz-server-side-encryption-customer-algorithm: AES256\r\n",
        "x-amz-request-payer: requester\r\n",
        "x-amz-expected-bucket-owner: 111122223333\r\n",
    ] {
        let (request, _) = read_with("GET", "/photos/k", header, 64).unwrap();
        assert_eq!(
            (request.kind, request.uncached),
            (Kind::GetObject, true),
            "{header}"
        );
    }
    // Any other resource of the object is another call, sent on whole.
    for query in ["acl", "uploadId=u", "tagging", "attributes"] {
        for method in ["GET", "HEAD"] {
            let target = format!("/photos/k?{query}");
            assert_eq!(kind(method, &target), Ok(Kind::Forward), "{method} {query}");
        }
    }
}

#[test]
fn writes_are_told_apart() {
    assert_eq!(kind("PUT", "/photos/k?x-id=PutObject"), Ok(Kind::PutObject));
    assert_eq!(kind("DELETE", "/photos/k"), Ok(Kind::DeleteObject));
    let copy = "Host: s3\r\nx-amz-copy-source: /photos/old\r\n";
    let r = read_with("PUT", "/photos/k?x-id=CopyObject", copy, 64)
        .unwrap()
        .0;
    assert_eq!(r.kind, Kind::CopyObject);
    assert_eq!(kind("PUT", "/photos/k?tagging"), Ok(Kind::Forward));
    assert_eq!(kind("DELETE", "/photos/k?versionId=1"), Ok(Kind::Forward));
}

#[test]
fn the_multipart_calls_are_told_apart_with_their_upload() {
    assert_eq!(kind("POST", "/photos/k?uploads"), Ok(Kind::CreateMultipart));
    assert_eq!(
        kind("POST", "/photos/k?uploads=&x-id=CreateMultipartUpload"),
        Ok(Kind::CreateMultipart)
    );
    let part = "/photos/k?x-id=UploadPart&partNumber=10000&uploadId=a%2Bb";
    let (upload, _) = read("PUT", part).unwrap();
    assert_eq!(upload.kind, Kind::UploadPart { part: 10_000 });
    assert_eq!(upload.upload.unwrap().get(part.as_bytes()), b"a%2Bb");
    let complete = "/photos/k?uploadId=u1";
    let (done, _) = read("POST", complete).unwrap();
    assert_eq!(done.kind, Kind::CompleteMultipart);
    assert_eq!(done.upload.unwrap().get(complete.as_bytes()), b"u1");
    let abort = "/photos/k?x-id=AbortMultipartUpload&uploadId=u1";
    assert_eq!(kind("DELETE", abort), Ok(Kind::AbortMultipart));
    // A part copied from another object, and the parts listed, are not.
    let copy = "Host: s3\r\nx-amz-copy-source: /photos/old\r\n";
    let copied = read_with("PUT", "/photos/k?partNumber=1&uploadId=u", copy, 64)
        .unwrap()
        .0;
    assert_eq!((copied.kind, copied.upload), (Kind::Forward, None));
    assert_eq!(kind("GET", "/photos/k?uploadId=u"), Ok(Kind::Forward));
}

#[test]
fn a_get_part_is_a_read_not_kept_and_relayed_by_ranges() {
    for target in [
        "/photos/k?part&partNumber=2&uploadId=u",
        "/photos/k?part=&partNumber=2&uploadId=u",
        "/photos/k?uploadId=u&partNumber=2&part&x-id=GetPart",
    ] {
        let (request, _) = read("GET", target).unwrap();
        assert_eq!(
            (request.kind, request.uncached, request.get_part),
            (Kind::GetObject, true, true),
            "{target}"
        );
        assert_eq!(request.upload, None, "{target}");
    }
    // Not a `GetPart`: `part` with a value, without its upload or its
    // number, with another parameter, or by another method.
    for (method, target) in [
        ("GET", "/photos/k?part=1&partNumber=2&uploadId=u"),
        ("GET", "/photos/k?part&partNumber=2"),
        ("GET", "/photos/k?part&uploadId=u"),
        ("GET", "/photos/k?part&partNumber=2&uploadId=u&acl"),
        ("HEAD", "/photos/k?part&partNumber=2&uploadId=u"),
        ("PUT", "/photos/k?part&partNumber=2&uploadId=u"),
    ] {
        let (request, _) = read(method, target).unwrap();
        assert_eq!(
            (request.kind, request.get_part),
            (Kind::Forward, false),
            "{method} {target}"
        );
    }
}

#[test]
fn a_malformed_part_or_upload_is_a_bad_argument() {
    for part in ["0", "10001", "", "1x", "99999999999", "-1"] {
        let target = format!("/photos/k?partNumber={part}&uploadId=u");
        assert_eq!(
            kind("PUT", &target),
            Err(RequestError::BadArgument),
            "{part}"
        );
    }
    assert_eq!(
        kind("PUT", "/photos/k?partNumber=1&uploadId="),
        Err(RequestError::BadArgument)
    );
    assert_eq!(
        kind("POST", "/photos/k?uploadId"),
        Err(RequestError::BadArgument)
    );
    // Twice is not one call.
    assert_eq!(
        kind("POST", "/photos/k?uploadId=a&uploadId=b"),
        Ok(Kind::Forward)
    );
}

#[test]
fn a_listing_is_a_get_of_a_bucket_with_list_type_2() {
    for target in [
        "/photos?list-type=2",
        "/photos/?list-type=2&prefix=a%2F&delimiter=%2F&max-keys=5",
    ] {
        let (r, key) = read("GET", target).unwrap();
        assert_eq!(
            (r.kind, r.target.origin, key.as_str()),
            (Kind::ListV2, 1, ""),
            "{target}"
        );
    }
    let host = "Host: photos.s3.example.com\r\n";
    assert_eq!(
        read_with("GET", "/?list-type=2&continuation-token=t", host, 8)
            .unwrap()
            .0
            .kind,
        Kind::ListV2
    );
    // The first version, the uploads, the versions, and a key: not.
    for target in [
        "/photos",
        "/photos?uploads&list-type=2",
        "/photos?versions&list-type=2",
        "/photos/k?list-type=2",
    ] {
        assert_eq!(kind("GET", target), Ok(Kind::Forward), "{target}");
    }
}

#[test]
fn calls_on_a_bucket_are_other_calls_and_calls_on_no_object_are_refused() {
    for method in ["GET", "HEAD", "PUT", "DELETE"] {
        assert_eq!(kind(method, "/photos"), Ok(Kind::Forward), "{method}");
        assert_eq!(kind(method, "/photos/"), Ok(Kind::Forward), "{method}");
    }
    assert_eq!(kind("POST", "/photos?delete"), Ok(Kind::Forward));
    assert_eq!(kind("POST", "/photos?uploads"), Err(RequestError::NoKey));
    assert_eq!(
        kind("POST", "/photos/?uploadId=u"),
        Err(RequestError::NoKey)
    );
    assert_eq!(
        kind("PUT", "/photos?partNumber=1&uploadId=u"),
        Err(RequestError::NoKey)
    );
    assert_eq!(
        kind("DELETE", "/photos?uploadId=u"),
        Err(RequestError::NoKey)
    );
    let copy = "Host: s3\r\nx-amz-copy-source: /photos/old\r\n";
    assert_eq!(
        read_with("PUT", "/photos", copy, 8),
        Err(RequestError::NoKey)
    );
}

#[test]
fn a_key_longer_than_its_room_or_badly_encoded_is_refused() {
    let host = "Host: s3\r\n";
    assert_eq!(read_with("GET", "/photos/abcd", host, 4).unwrap().1, "abcd");
    assert_eq!(
        read_with("GET", "/photos/abcde", host, 4),
        Err(RequestError::KeyTooLong)
    );
    // Three bytes encoded, each one byte decoded.
    assert_eq!(
        read_with("GET", "/photos/%41%42%43", host, 3).unwrap().1,
        "ABC"
    );
    for target in [
        "/photos/%",
        "/photos/%4",
        "/photos/%zz",
        "/photos/%ff",
        "/photos/%C3",
    ] {
        assert_eq!(read("GET", target), Err(RequestError::BadKey), "{target}");
    }
    // A plus is itself, and UTF-8 is a key.
    assert_eq!(read("GET", "/photos/a+b%C3%A9").unwrap().1, "a+bé");
}

#[test]
fn signing_styles_the_cache_does_not_serve_are_told() {
    let presigned =
        "/photos/k?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=a&X-Amz-Signature=s";
    assert_eq!(read("GET", presigned), Err(RequestError::Presigned));
    assert_eq!(
        read("GET", "/photos/k?x-amz-signature=s"),
        Err(RequestError::Presigned)
    );
    // Told before the bucket.
    assert_eq!(
        read("GET", "/nobody/k?X-Amz-Credential=c"),
        Err(RequestError::Presigned)
    );
    for header in [
        "x-amz-content-sha256: STREAMING-AWS4-HMAC-SHA256-PAYLOAD",
        "x-amz-content-sha256: STREAMING-UNSIGNED-PAYLOAD-TRAILER",
        "Content-Encoding: aws-chunked",
        "Content-Encoding: gzip, AWS-Chunked",
        "x-amz-decoded-content-length: 5",
    ] {
        let headers = format!("Host: s3\r\n{header}\r\n");
        assert_eq!(
            read_with("PUT", "/photos/k", &headers, 8),
            Err(RequestError::AwsChunked),
            "{header}"
        );
    }
    let signed = "Host: s3\r\nx-amz-content-sha256: UNSIGNED-PAYLOAD\r\nContent-Encoding: gzip\r\n";
    assert_eq!(
        read_with("PUT", "/photos/k", signed, 8).unwrap().0.kind,
        Kind::PutObject
    );
}

/// A key of 1 to 16 characters of any UTF-8.
fn any_key(tc: &TestCase) -> String {
    tc.draw(gs::text().min_size(1).max_size(16))
}

#[hegel::test(derandomize = true, database = None::<String>)]
fn a_key_encoded_as_sigv4_encodes_it_decodes_back(tc: TestCase) {
    let key = any_key(&tc);
    let mut encoded = vec![0u8; key.len() * 3];
    let n = uri_encode(key.as_bytes(), false, &mut encoded).unwrap();
    let encoded = String::from_utf8(encoded[..n].to_vec()).unwrap();
    let (r, back) = read("PUT", &format!("/photos/{encoded}?x-id=PutObject")).unwrap();
    assert_eq!((r.kind, back.as_str()), (Kind::PutObject, key.as_str()));
    // Virtual-hosted, the same; and in a room one byte short, too long.
    let host = "Host: photos.s3\r\n";
    let target = format!("/{encoded}");
    assert_eq!(read_with("GET", &target, host, key.len()).unwrap().1, key);
    let short = read_with("GET", &target, host, key.len() - 1);
    assert_eq!(short, Err(RequestError::KeyTooLong));
}
