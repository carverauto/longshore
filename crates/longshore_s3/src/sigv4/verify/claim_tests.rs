// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

use super::*;

const SIG: &str = "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41";
const CRED: &str = "AKID/20130524/us-east-1/s3/aws4_request";

fn parse(value: &str) -> Result<Claim<'_>, VerifyError> {
    Claim::parse(value.as_bytes())
}

#[test]
fn the_spacings_sdks_send_are_read() {
    for value in [
        format!("AWS4-HMAC-SHA256 Credential={CRED}, SignedHeaders=host;x-amz-date, Signature={SIG}"),
        format!("AWS4-HMAC-SHA256 Credential={CRED},SignedHeaders=host;x-amz-date,Signature={SIG}"),
        format!("AWS4-HMAC-SHA256  Credential={CRED} ,\tSignedHeaders=host;x-amz-date ,Signature={SIG} "),
        format!("AWS4-HMAC-SHA256\tSignature={SIG}, Credential={CRED}, SignedHeaders=host;x-amz-date"),
    ] {
        let c = parse(&value).unwrap_or_else(|e| panic!("{value}: {e:?}"));
        assert_eq!(c.access_key(), "AKID");
        assert_eq!(c.date(), b"20130524");
        assert_eq!((c.region(), c.service()), ("us-east-1", "s3"));
        assert_eq!(c.signed_headers(), "host;x-amz-date");
        assert_eq!(c.signature(), SIG.as_bytes());
    }
}

#[test]
fn each_refusal() {
    let with = |cred: &str, signed: &str, sig: &str| {
        format!("AWS4-HMAC-SHA256 Credential={cred}, SignedHeaders={signed}, Signature={sig}")
    };
    let malformed = [
        String::new(),
        "AWS4-HMAC-SHA256".into(),
        format!("aws4-hmac-sha256 Credential={CRED}, SignedHeaders=host, Signature={SIG}"),
        format!("Bearer {SIG}"),
        format!("AWS4-HMAC-SHA256 Credential={CRED}, SignedHeaders=host"),
        format!("AWS4-HMAC-SHA256 Credential={CRED}, SignedHeaders=host, Signature={SIG}, Other=1"),
        format!("AWS4-HMAC-SHA256 Credential={CRED}, Credential={CRED}, SignedHeaders=host, Signature={SIG}"),
        format!("AWS4-HMAC-SHA256 Credential={CRED}; SignedHeaders=host; Signature={SIG}"),
        format!("AWS4-HMAC-SHA256 Credential = {CRED}, SignedHeaders=host, Signature={SIG}"),
        format!("AWS4-HMAC-SHA256 Credential={CRED}, SignedHeaders=host, Signature={SIG},"),
        with("AKID/20130524/us-east-1/s3", "host", SIG),
        with("AKID/20130524/us-east-1/s3/aws4_request/x", "host", SIG),
        with("AKID/20130524/us-east-1/s3/aws4", "host", SIG),
        with("/20130524/us-east-1/s3/aws4_request", "host", SIG),
        with("AKID/2013052/us-east-1/s3/aws4_request", "host", SIG),
        with("AKID/2013052x/us-east-1/s3/aws4_request", "host", SIG),
        with("AKID/20130524//s3/aws4_request", "host", SIG),
        with("AKID/20130524/us-east-1//aws4_request", "host", SIG),
        with(CRED, "", SIG),
        with(CRED, "Host", SIG),
        with(CRED, "x-amz-date;host", SIG),
        with(CRED, "host;host", SIG),
        with(CRED, "host;;x", SIG),
        with(CRED, "host", &SIG[..63]),
        with(CRED, "host", &format!("{SIG}0")),
        with(CRED, "host", &SIG.to_ascii_uppercase()),
    ];
    for value in &malformed {
        assert_eq!(parse(value), Err(VerifyError::Malformed), "{value}");
    }
    assert_eq!(
        Claim::parse(b"AWS4-HMAC-SHA256 \xff"),
        Err(VerifyError::Malformed)
    );
    let long = format!(
        "{}/20130524/us-east-1/s3/aws4_request",
        "A".repeat(ACCESS_KEY_MAX + 1)
    );
    assert_eq!(parse(&with(&long, "host", SIG)), Err(VerifyError::TooLarge));
    let fits = format!(
        "{}/20130524/us-east-1/s3/aws4_request",
        "A".repeat(ACCESS_KEY_MAX)
    );
    assert!(parse(&with(&fits, "host", SIG)).is_ok());
    let names = |n: usize| {
        (0..n)
            .map(|i| format!("h{i:02}"))
            .collect::<Vec<_>>()
            .join(";")
    };
    assert!(parse(&with(CRED, &names(HEADERS_MAX), SIG)).is_ok());
    assert_eq!(
        parse(&with(CRED, &names(HEADERS_MAX + 1), SIG)),
        Err(VerifyError::TooLarge)
    );
    for other in ["AWS AKID:c2ln", "AWS4-ECDSA-P256-SHA256 Credential=x"] {
        assert_eq!(parse(other), Err(VerifyError::NotServed), "{other}");
    }
}
