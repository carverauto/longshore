// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The table of uploads by itself: parts kept and replaced, an upload
//! spoiled by a part past its row, freed and gone stale; and the
//! completions whose parts can become an object's blocks, and those
//! that cannot.

use super::{listed, Kept, Up, Uploads};
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::BufId;
use longshore_s3::multipart::{PartTag, UploadId};

const BLOCK: u32 = 100;

fn tag(n: u8) -> PartTag {
    PartTag::new(format!("\"tag{n}\"").as_bytes()).unwrap()
}

fn id(text: &str) -> UploadId {
    UploadId::new(text.as_bytes()).unwrap()
}

/// A completion's document listing `parts`, as numbers and tags as the
/// client writes them.
fn manifest(parts: &[(u32, &str)]) -> Vec<u8> {
    let mut doc = String::from("<CompleteMultipartUpload>");
    for (n, tag) in parts {
        doc += &format!("<Part><PartNumber>{n}</PartNumber><ETag>{tag}</ETag></Part>");
    }
    doc += "</CompleteMultipartUpload>";
    doc.into_bytes()
}

/// Parts kept of `lens` bytes each, the `n`th tagged `n + 1`.
fn kept(x: &mut Extents, lens: &[u32]) -> Vec<Kept> {
    let row = lens.iter().enumerate().map(|(n, len)| Kept {
        chunk: x.take(),
        len: *len,
        tag: Some(tag(n as u8 + 1)),
    });
    row.collect()
}

#[test]
fn a_completion_of_the_parts_kept_in_whole_blocks_is_their_object() {
    let mut x = Extents::new(BufId::new(0), 8);
    let parts = kept(&mut x, &[BLOCK, BLOCK, 7]);
    let doc = manifest(&[(1, "\"tag1\""), (2, "&quot;tag2&quot;"), (3, "tag3")]);
    assert_eq!(listed(&doc, &parts, BLOCK), Some((3, 2 * 100 + 7)));
}

#[test]
fn any_other_completion_is_not() {
    let mut x = Extents::new(BufId::new(0), 8);
    let parts = kept(&mut x, &[BLOCK, 50, BLOCK]);
    let all = [(1, "\"tag1\""), (2, "\"tag2\""), (3, "\"tag3\"")];
    assert_eq!(listed(&manifest(&all), &parts, BLOCK), None, "a part short");
    let whole = kept(&mut x, &[BLOCK, BLOCK, BLOCK]);
    let cases: [&[(u32, &str)]; 4] = [
        &[(1, "\"tag1\""), (3, "\"tag3\"")],
        &[(2, "\"tag2\""), (1, "\"tag1\"")],
        &[(1, "\"tag1\""), (2, "\"other\"")],
        &[],
    ];
    for parts_listed in cases {
        let doc = manifest(parts_listed);
        assert_eq!(listed(&doc, &whole, BLOCK), None, "{parts_listed:?}");
    }
    let missing = [Kept {
        chunk: None,
        len: BLOCK,
        tag: Some(tag(1)),
    }];
    assert_eq!(listed(&manifest(&all[..1]), &missing, BLOCK), None);
    assert_eq!(listed(b"<Part><PartNumber>x", &whole, BLOCK), None);
}

#[test]
fn a_part_is_kept_and_replaced_and_one_past_the_row_spoils_its_upload() {
    let mut x = Extents::new(BufId::new(0), 8);
    let mut table = Uploads::new(2, 2, 8);
    assert!(table.open((0, b"key"), &id("one"), 5));
    let u = table.find(0, b"key", &id("one")).unwrap();
    assert_eq!(table.find(0, b"key", &id("two")), None);
    assert_eq!(table.find(1, b"key", &id("one")), None);
    let mut released = Vec::new();
    let (a, b, c) = (x.take().unwrap(), x.take().unwrap(), x.take().unwrap());
    let mut keep = |into: &mut Uploads, n: u16, part: (Extent, u32, PartTag), now: u64| {
        into.keep((u, n), part, now, &mut |e: Extent| released.push(e))
    };
    assert_eq!(keep(&mut table, 1, (a, BLOCK, tag(1)), 6), Ok(()));
    assert_eq!(keep(&mut table, 1, (b, BLOCK, tag(9)), 7), Ok(()));
    assert_eq!(table.table[u].since, 7);
    assert_eq!(keep(&mut table, 3, (c, 1, tag(3)), 8), Err(c));
    assert_eq!(table.table[u].up, Up::Spoiled);
    assert_eq!(table.held().count(), 0, "a spoiled upload keeps nothing");
    assert_eq!(keep(&mut table, 2, (c, 1, tag(2)), 9), Err(c));
    // The part kept before is let go of when replaced, the other when
    // the upload is spoiled.
    assert_eq!(released, [a, b]);
}

#[test]
fn a_full_table_keeps_no_more_and_a_stale_upload_is_found() {
    let mut table = Uploads::new(1, 4, 8);
    assert!(!table.open((0, b"a key too long"), &id("one"), 0));
    assert!(table.open((0, b"a"), &id("one"), 10));
    assert!(!table.open((0, b"b"), &id("two"), 10));
    assert!(table.any());
    assert_eq!(table.stale(19, 10), None);
    assert_eq!(table.stale(20, 10), Some(0));
    table.free(0, &mut |_| {});
    assert!(!table.any());
    assert_eq!(table.stale(1_000, 10), None);
}
