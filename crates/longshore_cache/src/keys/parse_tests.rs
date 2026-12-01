// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

use super::super::KeysSizes;
use super::*;

fn table() -> Table {
    Table::new(
        KeysSizes::new(2, 2)
            .with_id_max(8)
            .with_secret_max(8)
            .with_prefix_max(4),
    )
}

fn read(text: &str) -> Result<Table, KeyFileError> {
    let mut t = table();
    parse(text.as_bytes(), &mut t).map(|()| t)
}

#[test]
fn keys_grants_comments_and_spacing() {
    let t = read(
        "# keys\n\n  # indented\r\nAKID1 s1 0:r: 7:rw:a%20b\r\n\tAKID2\t s2\t\t65535:-:x:y \n",
    )
    .unwrap();
    assert_eq!(t.len(), 2);
    assert_eq!((t.id(0), t.secret(0)), (&b"AKID1"[..], &b"s1"[..]));
    assert_eq!((t.id(1), t.secret(1)), (&b"AKID2"[..], &b"s2"[..]));
    assert_eq!(t.find(b"AKID2"), Some(1));
    assert_eq!(t.find(b"AKID3"), None);
    let g = t.grants(0);
    assert_eq!(
        (g[0].origin, g[0].read, g[0].write, t.prefix(0, 0)),
        (0, true, false, &b""[..])
    );
    assert_eq!(
        (g[1].origin, g[1].read, g[1].write, t.prefix(0, 1)),
        (7, true, true, &b"a b"[..])
    );
    let h = t.grants(1);
    assert_eq!(
        (h[0].origin, h[0].read, h[0].write, t.prefix(1, 0)),
        (65_535, false, false, &b"x:y"[..])
    );
    assert_eq!(t.broken(), None);
    // A key may have no grant: it is verified and allowed nothing.
    let bare = read("AKID s").unwrap();
    assert!(bare.grants(0).is_empty() && !bare.allows(0, 0, b"", false));
    assert_eq!(read("").map(|empty| empty.len()), Ok(0));
}

#[test]
fn each_refusal_names_its_line() {
    let at = |text: &str| {
        read(text)
            .map(|t| t.len())
            .map_err(|e| (e.line(), e.fault()))
    };
    for (text, line, fault) in [
        ("AKID", 1, KeyFault::Line),
        ("A s\nB", 2, KeyFault::Line),
        ("AKID/1 s", 1, KeyFault::Id),
        ("AK,ID s", 1, KeyFault::Id),
        ("AK=ID s", 1, KeyFault::Id),
        ("AKIDTOOLONG s", 1, KeyFault::Id),
        ("AK\u{e9} s", 1, KeyFault::Id),
        ("AKID secretlong", 1, KeyFault::Secret),
        ("AKID s\u{7f}", 1, KeyFault::Secret),
        ("A s\nA t", 2, KeyFault::Twice),
        ("A s\nB s\nC s", 3, KeyFault::Keys),
        ("A s 0:r:a 0:r:b 0:r:c", 1, KeyFault::Grants),
        ("A s 0:r:a 0:w:a", 1, KeyFault::Twice),
        ("A s 0:r", 1, KeyFault::Grant),
        ("A s 0", 1, KeyFault::Grant),
        ("A s :r:", 1, KeyFault::Grant),
        ("A s 65536:r:", 1, KeyFault::Grant),
        ("A s 000001:r:", 1, KeyFault::Grant),
        ("A s x:r:", 1, KeyFault::Grant),
        ("A s 0:x:", 1, KeyFault::Grant),
        ("A s 0:R:", 1, KeyFault::Grant),
        ("A s 0:r:%", 1, KeyFault::Grant),
        ("A s 0:r:%4", 1, KeyFault::Grant),
        ("A s 0:r:%zz", 1, KeyFault::Grant),
        ("A s 0:r:abcde", 1, KeyFault::Prefix),
    ] {
        assert_eq!(at(text), Err((line, fault)), "{text:?}");
    }
    // The same grant prefix in two origins, or the longest prefix that fits.
    assert_eq!(at("A s 0:r:a 1:r:a"), Ok(1));
    assert_eq!(at("A s 0:r:abcd 0:w:%61"), Ok(1));
}

#[test]
fn a_parse_starts_from_an_empty_table() {
    let mut t = table();
    parse(b"A s\nB t", &mut t).unwrap();
    parse(b"C u", &mut t).unwrap();
    assert_eq!((t.len(), t.find(b"A"), t.find(b"C")), (1, None, Some(0)));
    let mut other = table();
    parse(b"C u", &mut other).unwrap();
    assert!(t.same(&other));
    parse(b"C u 0:r:", &mut other).unwrap();
    assert!(!t.same(&other));
}
