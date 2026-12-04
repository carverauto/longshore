// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The S3 store against the in-tree HTTP server on one simulated `Io`, with
//! heap allocation forbidden while operations run.

#[cfg(test)]
mod common;
use common::*;

/// Keys as a store would be asked to hold them, including characters that
/// must be percent-encoded in the request and escaped in the listing.
const KEYS: [&str; 6] = [
    "logs/2026/a.bin",
    "logs/2026/b & c.bin",
    "logs/2026/d<e>.bin",
    "logs/2027/a.bin",
    "other/x",
    "zz top",
];

#[cfg(test)]
fn list_page(
    w: &mut World,
    prefix: &str,
    after: Option<&str>,
    max: u16,
) -> (Vec<(String, u64)>, bool) {
    w.s3.list(&mut w.io, 900, prefix, after, max, RX).unwrap();
    let Outcome::Listed { len } = w.last().outcome() else {
        panic!("list failed: {:?}", w.done.last())
    };
    let xml = w.io.buf(RX)[..len as usize].to_vec();
    let listing = Listing::parse(&xml).expect("the server's listing must parse");
    let keys = listing
        .entries()
        .map(|e| {
            let e = e.unwrap();
            let mut out = [0u8; 256];
            let n = unescape(e.key_raw(), &mut out).unwrap();
            (String::from_utf8(out[..n].to_vec()).unwrap(), e.size())
        })
        .collect();
    (keys, listing.is_truncated())
}

#[test]
fn list_pages_through_keys_by_prefix_in_order() {
    let mut w = world(30, Faults::default(), 3);
    for (i, key) in KEYS.iter().enumerate() {
        w.fill_tx(100 + i as u32, 0);
        w.s3.store(&mut w.io, i as u64, key, TX, 100 + i as u32, Checksum::None)
            .unwrap();
        assert_eq!(w.last().outcome(), Outcome::Stored, "{key}");
    }
    // Everything, in one page.
    let (all, truncated) = list_page(&mut w, "", None, 1000);
    assert!(!truncated);
    assert_eq!(
        all,
        KEYS.iter()
            .enumerate()
            .map(|(i, k)| (k.to_string(), 100 + i as u64))
            .collect::<Vec<_>>(),
        "sorted, with sizes, special characters intact"
    );

    // A prefix, two keys at a time, paging by the last key seen.
    let mut seen = vec![];
    let mut after: Option<String> = None;
    let mut pages = 0;
    loop {
        let (page, more) = list_page(&mut w, "logs/", after.as_deref(), 2);
        assert!(page.len() <= 2);
        seen.extend(page.iter().map(|p| p.0.clone()));
        pages += 1;
        if !more {
            break;
        }
        after = seen.last().cloned();
    }
    assert_eq!(seen, &KEYS[..4]);
    assert_eq!(
        pages, 2,
        "four keys, two per page: the second page is the last"
    );

    // Nothing matches.
    assert_eq!(list_page(&mut w, "nope/", None, 10), (vec![], false));
    // Listing after erasing reflects the erase.
    w.s3.erase(&mut w.io, 50, "logs/2026/a.bin").unwrap();
    assert_eq!(w.last().outcome(), Outcome::Erased);
    assert_eq!(list_page(&mut w, "logs/2026/", None, 10).0.len(), 2);
}

#[test]
fn list_is_retried_like_any_other_request() {
    let mut w = world(31, Faults::default(), 4);
    w.fill_tx(10, 0);
    w.s3.store(&mut w.io, 1, "k", TX, 10, Checksum::None)
        .unwrap();
    assert_eq!(w.last().outcome(), Outcome::Stored);
    w.server.script(Behavior::Status(503));
    w.server.script(Behavior::CloseBeforeResponse);
    w.s3.list(&mut w.io, 2, "", None, 10, RX).unwrap();
    let d = w.last();
    assert!(
        matches!(d.outcome(), Outcome::Listed { .. }) && d.attempts() == 3,
        "{d:?}"
    );
    assert_eq!(
        w.s3.list(&mut w.io, 3, &"é".repeat(513), None, 10, RX),
        Err(SubmitError::BadKey),
        "a prefix longer than any key, once encoded"
    );
}

/// One page of a delimiter listing: its keys, its common prefixes, and the
/// token to resume it with if it was cut short.
#[cfg(test)]
fn delimited_page(
    w: &mut World,
    token: Option<&str>,
    max: u16,
) -> (Vec<String>, Vec<String>, Option<String>) {
    match token {
        None => w.s3.list_with(&mut w.io, 901, "", None, max, Some("/"), RX),
        Some(t) => {
            w.s3.list_continue(&mut w.io, 901, "", t, max, Some("/"), RX)
        }
    }
    .unwrap();
    let Outcome::Listed { len } = w.last().outcome() else {
        panic!("list failed: {:?}", w.done.last())
    };
    let xml = w.io.buf(RX)[..len as usize].to_vec();
    let listing = Listing::parse(&xml).expect("the server's listing must parse");
    let text = |raw: &[u8]| {
        let mut out = [0u8; 256];
        let n = unescape(raw, &mut out).unwrap();
        String::from_utf8(out[..n].to_vec()).unwrap()
    };
    let keys = listing
        .entries()
        .map(|e| text(e.unwrap().key_raw()))
        .collect();
    let prefixes = listing
        .common_prefixes()
        .map(|p| text(p.unwrap()))
        .collect();
    assert_eq!(
        listing.is_truncated(),
        listing.next_token_raw().is_some(),
        "a token comes with a truncated page and only then"
    );
    (keys, prefixes, listing.next_token_raw().map(text))
}

#[test]
fn a_delimiter_listing_pages_by_continuation_token_past_common_prefixes() {
    let mut w = world(31, Faults::default(), 3);
    for (i, key) in KEYS.iter().enumerate() {
        w.fill_tx(10, 0);
        w.s3.store(&mut w.io, i as u64, key, TX, 10, Checksum::None)
            .unwrap();
        assert_eq!(w.last().outcome(), Outcome::Stored, "{key}");
    }
    // One entry per page, so every page but the last ends on something,
    // and the first two end on a common prefix.
    let (mut keys, mut prefixes, mut pages) = (Vec::new(), Vec::new(), 0);
    let mut token: Option<String> = None;
    loop {
        let (k, p, next) = delimited_page(&mut w, token.as_deref(), 1);
        assert_eq!(k.len() + p.len(), 1, "one entry per page");
        keys.extend(k);
        prefixes.extend(p);
        pages += 1;
        match next {
            Some(t) => token = Some(t),
            None => break,
        }
        assert!(pages < 10, "the listing does not end");
    }
    // Each prefix once, though each stands for several keys.
    assert_eq!(prefixes, ["logs/", "other/"]);
    assert_eq!(keys, ["zz top"]);
    assert_eq!(pages, 3);
}

#[test]
fn a_continuation_token_is_not_a_key_and_an_empty_one_is_refused() {
    let mut w = world(32, Faults::default(), 3);
    for (i, key) in KEYS.iter().enumerate() {
        w.fill_tx(10, 0);
        w.s3.store(&mut w.io, i as u64, key, TX, 10, Checksum::None)
            .unwrap();
        assert_eq!(w.last().outcome(), Outcome::Stored);
    }
    let (_, prefixes, token) = delimited_page(&mut w, None, 1);
    assert_eq!(prefixes, ["logs/"]);
    let token = token.expect("a truncated page has a token");
    assert!(!KEYS.contains(&token.as_str()) && token != "logs/");
    // Passed as a key to start after, it does not resume the listing:
    // the token route gives the next prefix, and this does not.
    w.s3.list_with(&mut w.io, 902, "", Some(&token), 1, Some("/"), RX)
        .unwrap();
    let Outcome::Listed { len } = w.last().outcome() else {
        panic!()
    };
    let xml = w.io.buf(RX)[..len as usize].to_vec();
    let listing = Listing::parse(&xml).unwrap();
    assert_eq!(listing.common_prefixes().count(), 0);
    let (_, resumed, _) = delimited_page(&mut w, Some(&token), 1);
    assert_eq!(resumed, ["other/"]);
    assert_eq!(
        w.s3.list_continue(&mut w.io, 903, "", "", 1, Some("/"), RX),
        Err(SubmitError::BadKey)
    );
    let long = "x".repeat(longshore_s3::s3::LIST_TOKEN_ENCODED_MAX + 1);
    assert_eq!(
        w.s3.list_continue(&mut w.io, 904, "", &long, 1, Some("/"), RX),
        Err(SubmitError::BadKey)
    );
}

#[test]
fn a_page_that_ends_on_a_long_common_prefix_resumes_by_its_token() {
    let mut w = world(33, Faults::default(), 3);
    let long = "a".repeat(120);
    let keys = [format!("{long}/x"), format!("{long}/y"), "b".to_string()];
    for (i, key) in keys.iter().enumerate() {
        w.fill_tx(10, 0);
        w.s3.store(&mut w.io, i as u64, key, TX, 10, Checksum::None)
            .unwrap();
        assert_eq!(w.last().outcome(), Outcome::Stored, "{key}");
    }
    let (_, prefixes, token) = delimited_page(&mut w, None, 1);
    assert_eq!(prefixes, [format!("{long}/")]);
    let (resumed, _, next) = delimited_page(&mut w, token.as_deref(), 1);
    assert_eq!(resumed, ["b"]);
    assert_eq!(next, None);
}

#[test]
fn a_token_at_the_limit_fits_beside_the_longest_prefix() {
    let mut w = world(34, Faults::default(), 3);
    let prefix = "a".repeat(longshore_s3::s3::KEY_ENCODED_MAX);
    let token = "b".repeat(longshore_s3::s3::LIST_TOKEN_ENCODED_MAX);
    assert_ne!(
        w.s3.list_continue(&mut w.io, 905, &prefix, &token, 1000, Some("/"), RX),
        Err(SubmitError::BadKey)
    );
}

/// A bucket name of the longest length.
const LONGEST_BUCKET: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// A listing with a long prefix, a full-length delimiter, and a token or
/// start key of the longest length, in a bucket of the longest name
/// addressed in the path, reaches the store and is answered.
#[test]
fn a_long_prefix_in_a_max_path_bucket_pages_with_max_token_and_start_after() {
    assert_eq!(LONGEST_BUCKET.len(), longshore_s3::s3::BUCKET_MAX);
    let mut io = SimIo::new(LIMITS, 36, Faults::default());
    let mut server = Server::new(
        server::ServerConfig::builder(Sock::new(0), CONNS, 1 + CONNS, 0, BUF, 2 << 40)
            .head_max(HEAD_MAX)
            .objects_max(8)
            .build()
            .unwrap(),
    );
    server.verify_requests(signing::verify_sigv4);
    server.serve_bucket_in_path(LONGEST_BUCKET);
    let _: SocketAddr = server.start(&mut io, ADDR).unwrap();
    let cfg = s3_config(1, false)
        .with_host("objects.test".into())
        .with_bucket_in_path(Some(LONGEST_BUCKET.into()));
    let mut w = finish_world(io, server, cfg);

    let prefix = "a".repeat(1023);
    let token = "t".repeat(1024);
    let start_after = "s".repeat(1024);
    let delimiter = "d".repeat(64);
    let listed = |world: &mut World, asked: u64| {
        let done = world.last();
        assert!(
            matches!(done.outcome(), Outcome::Listed { .. }),
            "{asked}: {done:?}"
        );
    };

    assert_eq!(
        w.s3.list_continue(
            &mut w.io,
            906,
            &prefix,
            &token,
            u16::MAX,
            Some(&delimiter),
            RX,
        ),
        Ok(())
    );
    listed(&mut w, 906);

    assert_eq!(
        w.s3.list(&mut w.io, 907, &prefix, Some(&start_after), u16::MAX, RX),
        Ok(())
    );
    listed(&mut w, 907);

    assert_eq!(
        w.s3.list_with(
            &mut w.io,
            908,
            &prefix,
            Some(&start_after),
            u16::MAX,
            Some(&delimiter),
            RX,
        ),
        Ok(())
    );
    listed(&mut w, 908);
}

/// A key that fits the path fits a listing's query too, though the query
/// encodes every `/` the path keeps: a page can always resume after it.
#[test]
fn a_full_length_key_of_slashes_resumes_a_listing() {
    let mut w = world(37, Faults::default(), 3);
    let key = "a/".repeat(512);
    w.fill_tx(10, 0);
    // The key fits the path: the store is asked for it.
    assert_ne!(
        w.s3.store(&mut w.io, 1, &key, TX, 10, Checksum::None),
        Err(SubmitError::BadKey)
    );
    let _: Done = w.last();
    assert_eq!(w.s3.list(&mut w.io, 2, &key, Some(&key), 1000, RX), Ok(()));
    let done = w.last();
    assert!(matches!(done.outcome(), Outcome::Listed { .. }), "{done:?}");
}

/// A page cannot be asked for with no keys: zero is sent as one.
#[test]
fn a_page_of_no_keys_is_asked_for_as_a_page_of_one() {
    let mut w = world(35, Faults::default(), 3);
    for (i, key) in KEYS.iter().enumerate() {
        w.fill_tx(10, 0);
        w.s3.store(&mut w.io, i as u64, key, TX, 10, Checksum::None)
            .unwrap();
        assert_eq!(w.last().outcome(), Outcome::Stored, "{key}");
    }
    assert_eq!(
        list_page(&mut w, "", None, 0),
        (vec![(KEYS[0].to_string(), 10)], true)
    );
    assert_eq!(
        list_page(&mut w, "", None, 1),
        list_page(&mut w, "", None, 0)
    );
}
