// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Property tests (Hegel) of the log's bytes: any header, owner and
//! entries are read back as written, a record of any entries is read
//! back whole and holds them in order, and no prefix of it is taken for
//! a record.

use super::{record, seal, Entry, Header, Owner, Record, Shape, RECORD_HEAD};
use hegel::generators as gs;
use hegel::TestCase;

fn shape(tc: &TestCase) -> Shape {
    Shape {
        block: tc.draw(gs::integers::<u32>()),
        head: tc.draw(gs::integers::<u32>()),
        chunks: tc.draw(gs::integers::<u32>()),
        drives: tc.draw(gs::integers::<u32>()),
    }
}

fn id(tc: &TestCase) -> [u8; 16] {
    tc.draw(gs::integers::<u128>()).to_le_bytes()
}

/// Bytes of at most `most`, leaked so that an entry may borrow them.
fn text(tc: &TestCase, most: usize) -> &'static [u8] {
    tc.draw(gs::binary().max_size(most)).leak()
}

/// Any entry of any kind with any fields.
fn entry(tc: &TestCase) -> Entry<'static> {
    let n = || tc.draw(gs::integers::<u32>());
    match tc.draw(gs::integers::<u8>().max_value(6)) {
        0 => Entry::Path {
            slot: n(),
            size: tc.draw(gs::integers::<u64>()),
            origin: tc.draw(gs::integers::<u16>()),
            etag: text(tc, 255),
            key: text(tc, 1024),
            heads: tc.draw(gs::booleans()).then(|| text(tc, 512)),
        },
        1 => Entry::Add {
            slot: n(),
            block: n(),
            chunk: n(),
            len: n(),
            crc: n(),
        },
        2 => Entry::Free { chunk: n() },
        3 => Entry::Saved {
            slot: n(),
            block: n(),
            chunk: n(),
            len: n(),
            crc: n(),
            rank: n(),
        },
        4 => Entry::Mark,
        5 => Entry::Retracted { boot: id(tc) },
        _ => Entry::Saving,
    }
}

#[hegel::test]
fn a_header_and_an_owner_are_read_back_as_written(tc: TestCase) {
    let header = Header {
        shape: shape(&tc),
        boot: id(&tc),
        owner: id(&tc),
    };
    let owner = Owner {
        shape: shape(&tc),
        drive: tc.draw(gs::integers::<u32>()),
        owner: id(&tc),
    };
    let mut out = vec![0u8; Header::LEN + 8];
    header.put(&mut out);
    assert_eq!(Header::get(&out), Some(header));
    assert_eq!(Owner::get(&out), None, "a header is no owner");
    owner.put(&mut out);
    assert_eq!(Owner::get(&out), Some(owner));
}

/// Entries written one after another are read back one after another,
/// each in the length it says, and a record of them is read back whole,
/// while every prefix of the record is a record cut short.
#[hegel::test]
fn a_record_of_any_entries_is_read_back_whole(tc: TestCase) {
    let entries: Vec<Entry<'static>> = (0..tc.draw(gs::integers::<usize>().max_value(8)))
        .map(|_| entry(&tc))
        .collect();
    let len: usize = entries.iter().map(Entry::len).sum();
    let mut bytes = vec![0u8; RECORD_HEAD + len];
    let mut at = RECORD_HEAD;
    for e in &entries {
        e.put(&mut bytes[at..at + e.len()]);
        at += e.len();
    }
    let mut rest = &bytes[RECORD_HEAD..];
    for e in &entries {
        let (read, after) = Entry::get(rest).expect("an entry written is read");
        assert_eq!(read, *e);
        assert_eq!(rest.len() - after.len(), e.len());
        rest = after;
    }
    assert!(rest.is_empty());
    seal(&mut bytes);
    let most = len.max(1);
    let got = record(&bytes, most);
    if entries.is_empty() {
        assert_eq!(got, Record::Bad, "no record has no entry");
        return;
    }
    assert_eq!(
        got,
        Record::Whole {
            entries: &bytes[RECORD_HEAD..],
            len: bytes.len()
        }
    );
    let cut = tc.draw(gs::integers::<usize>().max_value(bytes.len() - 1));
    assert_eq!(record(&bytes[..cut], most), Record::Cut);
    assert_eq!(record(&bytes, len - 1), Record::Bad, "more than the most");
}
