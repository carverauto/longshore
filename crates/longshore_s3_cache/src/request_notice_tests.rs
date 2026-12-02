// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A client's notice that it wrote an object at the origin: a POST of
//! the object with the notice's parameter and nothing else.

use super::tests::{kind, read};
use super::{Kind, RequestError};

#[test]
fn a_post_of_an_object_with_the_notice_alone_is_a_notice() {
    let (request, key) = read("POST", "/photos/a/b.jpg?x-longshore-notice").unwrap();
    assert_eq!((request.kind, key.as_str()), (Kind::Notice, "a/b.jpg"));
    assert_eq!(request.target.origin, 1);
    assert_eq!(
        kind("POST", "/photos/k?x-longshore-notice="),
        Ok(Kind::Notice)
    );
    assert_eq!(
        kind("POST", "/photos/k?x-id=Notice&x-longshore-notice"),
        Ok(Kind::Notice)
    );
}

#[test]
fn a_notice_with_anything_else_is_no_notice() {
    for target in [
        "/photos/k?x-longshore-notice&uploads",
        "/photos/k?x-longshore-notice&uploadId=1",
        "/photos/k?x-longshore-notice&x-longshore-notice",
        "/photos/k?x-longshore-notice&acl",
    ] {
        assert_eq!(kind("POST", target), Ok(Kind::Forward), "{target}");
    }
    for method in ["GET", "PUT", "DELETE", "HEAD"] {
        let got = kind(method, "/photos/k?x-longshore-notice");
        assert_eq!(got, Ok(Kind::Forward), "{method}");
    }
    assert_eq!(
        kind("POST", "/photos?x-longshore-notice"),
        Err(RequestError::NoKey)
    );
}
