// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Property tests (Hegel) for SigV4 verification against the signing
//! side: every request the signer signs verifies, however a client
//! presents it on the wire, and a change to anything signed, the secret,
//! or a clock past the window makes it fail.

use hegel::generators as gs;
use hegel::TestCase;
use longshore_http_client::head::parse_request;
use longshore_s3::sigv4::verify::{claim, verify, Received, VerifyError, DATE_WINDOW_SECS};
use longshore_s3::sigv4::{authorization, uri_encode, Request, Scope, UNSIGNED_PAYLOAD};
use longshore_s3::time::amz_date;

const REGION: &str = "us-test-1";
const VALUE: &[u8] = b"abcXYZ019/+=;:,.\"'()*_~!@#$%^&";
const NAME: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789-";

/// A request as a client means it: what is signed, and who signs it when.
#[derive(Clone, Debug)]
struct Meant {
    method: &'static str,
    key: Vec<u8>,
    /// Names and values, already encoded as a signer encodes them.
    query: Vec<(String, String)>,
    /// Signed headers beside host, the date and the payload hash: lower
    /// case names, values of words joined by single spaces.
    headers: Vec<(String, String)>,
    payload: String,
    /// The first of `headers` is sent twice, with a second value.
    repeat: bool,
    access_key: String,
    secret: String,
    secs: u64,
}

fn pick(tc: &TestCase, from: &[u8], min: usize, max: usize) -> String {
    let picks = tc.draw(gs::binary().min_size(min).max_size(max));
    picks
        .iter()
        .map(|b| from[*b as usize % from.len()] as char)
        .collect()
}

fn n(tc: &TestCase, min: usize, max: usize) -> usize {
    tc.draw(gs::integers::<usize>().min_value(min).max_value(max))
}

#[cfg(test)]
fn enc(bytes: &[u8], slash: bool) -> String {
    let mut out = vec![0u8; bytes.len() * 3];
    let len = uri_encode(bytes, slash, &mut out).unwrap();
    String::from_utf8(out[..len].to_vec()).unwrap()
}

fn draw(tc: &TestCase) -> Meant {
    let methods = ["GET", "PUT", "HEAD", "DELETE", "POST"];
    let headers = (0..n(tc, 0, 8))
        .map(|i| {
            let words: Vec<String> = (0..n(tc, 1, 3)).map(|_| pick(tc, VALUE, 1, 8)).collect();
            (
                format!("x-amz-meta-{i}{}", pick(tc, NAME, 1, 6)),
                words.join(" "),
            )
        })
        .collect();
    let query = (0..n(tc, 0, 6))
        .map(|i| {
            let name = format!("q{i}{}", pick(tc, NAME, 0, 4));
            let value = tc.draw(gs::binary().max_size(12));
            (enc(name.as_bytes(), true), enc(&value, true))
        })
        .collect();
    let payload = if tc.draw(gs::booleans()) {
        UNSIGNED_PAYLOAD.to_string()
    } else {
        let hash = tc.draw(gs::binary().min_size(32).max_size(32));
        hash.iter().map(|b| format!("{b:02x}")).collect()
    };
    Meant {
        method: methods[n(tc, 0, methods.len() - 1)],
        key: tc.draw(gs::binary().min_size(1).max_size(64)),
        query,
        headers,
        payload,
        repeat: tc.draw(gs::booleans()),
        access_key: pick(tc, b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567", 16, 20),
        secret: pick(tc, b"abcdefghijKLMNOPQRST0123456789/+", 40, 40),
        secs: tc.draw(
            gs::integers::<u64>()
                .min_value(1_000)
                .max_value(4_102_444_800),
        ),
    }
}

#[cfg(test)]
impl Meant {
    fn date(&self) -> String {
        String::from_utf8(amz_date(self.secs).to_vec()).unwrap()
    }

    /// Every signed header, as the signer is given them.
    fn signed(&self) -> Vec<(String, String)> {
        let mut all = vec![
            ("host".to_string(), "bucket.cache.test".to_string()),
            ("x-amz-date".to_string(), self.date()),
            ("x-amz-content-sha256".to_string(), self.payload.clone()),
        ];
        all.extend(self.headers.iter().cloned());
        if let (true, Some((name, _))) = (self.repeat, self.headers.first()) {
            all.push((name.clone(), "second value".into()));
        }
        all
    }

    /// The `Authorization` value the signer writes for this request.
    fn authorization(&self) -> String {
        let headers = self.signed();
        let h: Vec<(&str, &str)> = headers
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let q: Vec<(&str, &str)> = self
            .query
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let path = format!("/{}", enc(&self.key, false));
        let req = Request::new(self.method, &path, &q, &h, &self.payload);
        let date = amz_date(self.secs);
        let scope = Scope::new(&self.access_key, &self.secret, REGION, "s3", &date);
        let mut out = [0u8; 4096];
        let len = authorization(&req, &scope, &mut out).unwrap();
        String::from_utf8(out[..len].to_vec()).unwrap()
    }

    /// The head a client sends, presented as the test case chooses: any
    /// unreserved byte escaped or not, hex in either case, names in any
    /// case, headers in any order, whitespace around and between words,
    /// and headers that are not signed.
    fn wire(&self, tc: &TestCase, auth: &str) -> Vec<u8> {
        // An unreserved character escaped, now and then; the hex digits
        // of an escape already there are left as they are.
        let escape = |text: &str| -> String {
            let mut out = String::new();
            let mut inside = 0;
            for c in text.chars() {
                if c == '%' {
                    inside = 2;
                    out.push(c);
                } else if inside > 0 {
                    inside -= 1;
                    out.push(c);
                } else if c.is_ascii_alphanumeric()
                    && tc.draw(gs::integers::<u8>().max_value(7)) == 0
                {
                    let hex = format!("%{:02X}", c as u8);
                    out += &if tc.draw(gs::booleans()) {
                        hex.to_lowercase()
                    } else {
                        hex
                    };
                } else {
                    out.push(c);
                }
            }
            out
        };
        let mut target = format!("/{}", escape(&enc(&self.key, false)));
        for (k, (name, value)) in self.query.iter().enumerate() {
            target += if k == 0 { "?" } else { "&" };
            target += &format!("{}={}", escape(name), escape(value));
        }
        let mut lines: Vec<(String, String)> = self.signed();
        lines.push(("authorization".into(), auth.into()));
        lines.push(("user-agent".into(), "aws-sdk test".into()));
        for i in (1..lines.len()).rev() {
            lines.swap(i, n(tc, 0, i));
        }
        // A repeated name's values stay in the order they were signed.
        if let Some((first, _)) = self.headers.first() {
            let mut values = self
                .signed()
                .into_iter()
                .filter(|(a, _)| a == first)
                .map(|(_, v)| v);
            for line in lines.iter_mut().filter(|(a, _)| a == first) {
                line.1 = values.next().unwrap();
            }
        }
        let space = |min: usize| -> String {
            (0..n(tc, min, 2))
                .map(|_| if tc.draw(gs::booleans()) { ' ' } else { '\t' })
                .collect()
        };
        let mut text = format!("{} {target} HTTP/1.1\r\n", self.method);
        for (name, value) in &lines {
            let name = if tc.draw(gs::booleans()) {
                name.to_ascii_uppercase()
            } else {
                name.clone()
            };
            let value = if name.eq_ignore_ascii_case("authorization") {
                value.clone()
            } else {
                value.split(' ').collect::<Vec<_>>().join(&space(1))
            };
            text += &format!("{name}:{}{value}{}\r\n", space(0), space(0));
        }
        text += "\r\n";
        text.into_bytes()
    }
}

#[cfg(test)]
fn check(buf: &[u8], secret: &str, now: u64) -> Result<(), VerifyError> {
    let head = parse_request(buf, 65_535)
        .unwrap_or_else(|e| panic!("{e:?}: {}", String::from_utf8_lossy(buf)))
        .unwrap();
    let received = Received::new(&head, buf);
    let claimed = claim(&received)?;
    verify(&received, &claimed, secret, REGION, "s3", now)
}

/// Every request the signer signs verifies, within the window either way.
#[hegel::test]
fn what_the_signer_signs_verifies(tc: TestCase) {
    let meant = draw(&tc);
    let auth = meant.authorization();
    let skew = tc.draw(gs::integers::<u64>().max_value(DATE_WINDOW_SECS));
    let now = if tc.draw(gs::booleans()) {
        meant.secs + skew
    } else {
        meant.secs - skew
    };
    let buf = meant.wire(&tc, &auth);
    assert_eq!(
        check(&buf, &meant.secret, now),
        Ok(()),
        "{}",
        String::from_utf8_lossy(&buf)
    );
}

#[cfg(test)]
/// One change to what was signed, made after signing.
fn changed(tc: &TestCase, meant: &Meant) -> Meant {
    let mut c = meant.clone();
    match n(tc, 0, 4) {
        0 => c.method = if c.method == "GET" { "PUT" } else { "GET" },
        1 => {
            let at = n(tc, 0, c.key.len() - 1);
            c.key[at] = c.key[at].wrapping_add(1 + tc.draw(gs::integers::<u8>().max_value(254)));
        }
        2 if !c.query.is_empty() => {
            let at = n(tc, 0, c.query.len() - 1);
            c.query[at].1.push('x');
        }
        3 if !c.headers.is_empty() => {
            let at = n(tc, 0, c.headers.len() - 1);
            let value = c.headers[at].1.clone().into_bytes();
            let solid: Vec<usize> = (0..value.len()).filter(|i| value[*i] != b' ').collect();
            let pos = solid[n(tc, 0, solid.len() - 1)];
            let mut bytes = value;
            bytes[pos] = if bytes[pos] == b'a' { b'b' } else { b'a' };
            c.headers[at].1 = String::from_utf8(bytes).unwrap();
        }
        _ => {
            c.payload = if c.payload == UNSIGNED_PAYLOAD {
                "0".repeat(64)
            } else {
                UNSIGNED_PAYLOAD.into()
            }
        }
    }
    c
}

/// A change to anything signed, another secret, or a clock past the
/// window, and the request fails.
#[hegel::test]
fn a_change_to_what_was_signed_fails(tc: TestCase) {
    let meant = draw(&tc);
    let auth = meant.authorization();
    let other = changed(&tc, &meant);
    let changed_buf = other.wire(&tc, &auth);
    assert_eq!(
        check(&changed_buf, &meant.secret, meant.secs),
        Err(VerifyError::Mismatch),
        "{other:?}"
    );

    let buf = meant.wire(&tc, &auth);
    let mut secret = meant.secret.clone().into_bytes();
    let at = n(&tc, 0, secret.len() - 1);
    secret[at] = if secret[at] == b'a' { b'b' } else { b'a' };
    let wrong = String::from_utf8(secret).unwrap();
    assert_eq!(check(&buf, &wrong, meant.secs), Err(VerifyError::Mismatch));

    let past = tc.draw(
        gs::integers::<u64>()
            .min_value(DATE_WINDOW_SECS + 1)
            .max_value(1 << 40),
    );
    let now = if tc.draw(gs::booleans()) {
        meant.secs + past
    } else {
        meant.secs.saturating_sub(past)
    };
    if now.abs_diff(meant.secs) > DATE_WINDOW_SECS {
        assert_eq!(check(&buf, &meant.secret, now), Err(VerifyError::Stale));
    }

    // A signature with one digit changed.
    let mut sig = auth.clone().into_bytes();
    let digit = sig.len() - 1 - n(&tc, 0, 63);
    sig[digit] = if sig[digit] == b'0' { b'1' } else { b'0' };
    let resigned = meant.wire(&tc, &String::from_utf8(sig).unwrap());
    assert_eq!(
        check(&resigned, &meant.secret, meant.secs),
        Err(VerifyError::Mismatch)
    );
}
