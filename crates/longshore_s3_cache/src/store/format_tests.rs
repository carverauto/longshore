// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The log's bytes: what is written is read back, the layout is the one
//! written down here, and bytes cut short or changed are not taken for a
//! header, an owner, an entry or a record.

use super::{record, seal, Entry, Header, Owner, Record, Shape, FORMAT, RECORD_HEAD};

const SHAPE: Shape = Shape {
    block: 0x0010_0000,
    head: 0x1000,
    chunks: 0x0102_0304,
    drives: 3,
};

fn header() -> Header {
    Header {
        shape: SHAPE,
        boot: [0xb0; 16],
        owner: [0x0e; 16],
    }
}

fn owner() -> Owner {
    Owner {
        shape: SHAPE,
        drive: 2,
        owner: [0x0e; 16],
    }
}

fn entries() -> [Entry<'static>; 6] {
    [
        Entry::Saved {
            slot: 0x0a00_0007,
            block: 0x00ab_cdef,
            chunk: 0x0102_0304,
            len: 0x0001_0000,
            crc: 0xdead_beef,
            rank: 0x0000_0102,
        },
        Entry::Mark,
        Entry::Path {
            slot: 0x0a00_0007,
            size: 0x0102_0304_0506_0708,
            origin: 0x0a0b,
            etag: b"\"etag\"",
            key: b"a/key",
            heads: Some(b"Content-Type: text/plain\r\n"),
        },
        Entry::Add {
            slot: 0x0a00_0007,
            block: 0x00ab_cdef,
            chunk: 0x0102_0304,
            len: 0x0001_0000,
            crc: 0xdead_beef,
        },
        Entry::Free { chunk: 0x0102_0304 },
        Entry::Path {
            slot: 1,
            size: 0,
            origin: 0,
            etag: b"e",
            key: b"k",
            heads: None,
        },
    ]
}

/// The bytes of `entry`.
fn bytes(entry: &Entry<'_>) -> Vec<u8> {
    let mut out = vec![0xee; entry.len()];
    entry.put(&mut out);
    out
}

#[test]
fn a_header_is_read_back_and_laid_out_as_written_down() {
    let mut out = [0xee; Header::LEN + 4];
    header().put(&mut out);
    assert_eq!(Header::get(&out), Some(header()));
    assert_eq!(Header::get(&out[..Header::LEN]), Some(header()));
    assert_eq!(&out[..8], b"lngshrL\x01");
    assert_eq!(out[8..12], FORMAT.to_le_bytes());
    assert_eq!(out[12..16], [0x00, 0x00, 0x10, 0x00], "the block");
    assert_eq!(out[16..20], [0x00, 0x10, 0x00, 0x00], "the head of a file");
    assert_eq!(out[20..24], [0x04, 0x03, 0x02, 0x01], "the chunks");
    assert_eq!(out[24..28], [3, 0, 0, 0], "the drives");
    assert_eq!(out[28..44], [0xb0; 16]);
    assert_eq!(out[44..60], [0x0e; 16]);
    assert_eq!(out[60..64], longshore_crc::crc32c(&out[..60]).to_le_bytes());
    assert_eq!(out[64..], [0xee; 4], "and no byte more");
    assert_eq!(Header::LEN, 64);
}

#[test]
fn an_owner_is_read_back_and_laid_out_as_written_down() {
    let mut out = [0xee; Owner::LEN + 4];
    owner().put(&mut out);
    assert_eq!(Owner::get(&out), Some(owner()));
    assert_eq!(&out[..8], b"lngshrF\x01");
    assert_eq!(out[8..12], FORMAT.to_le_bytes());
    assert_eq!(out[12..16], [0x00, 0x00, 0x10, 0x00]);
    assert_eq!(out[16..20], [0x00, 0x10, 0x00, 0x00]);
    assert_eq!(out[20..24], [0x04, 0x03, 0x02, 0x01]);
    assert_eq!(out[24..28], [3, 0, 0, 0]);
    assert_eq!(out[28..32], [2, 0, 0, 0], "which drive");
    assert_eq!(out[32..48], [0x0e; 16]);
    assert_eq!(out[48..52], longshore_crc::crc32c(&out[..48]).to_le_bytes());
    assert_eq!(out[52..], [0xee; 4]);
    assert_eq!(Owner::LEN, 52);
}

#[test]
fn a_header_or_an_owner_cut_short_or_changed_is_none() {
    let mut log = [0; Header::LEN];
    header().put(&mut log);
    let mut file = [0; Owner::LEN];
    owner().put(&mut file);
    for cut in 0..Header::LEN {
        assert_eq!(Header::get(&log[..cut]), None, "{cut} bytes");
    }
    for cut in 0..Owner::LEN {
        assert_eq!(Owner::get(&file[..cut]), None, "{cut} bytes");
    }
    // Any bit of either changed: the checksum, or what it covers.
    for bit in 0..Header::LEN * 8 {
        let mut changed = log;
        changed[bit / 8] ^= 1 << (bit % 8);
        assert_eq!(Header::get(&changed), None, "bit {bit}");
    }
    for bit in 0..Owner::LEN * 8 {
        let mut changed = file;
        changed[bit / 8] ^= 1 << (bit % 8);
        assert_eq!(Owner::get(&changed), None, "bit {bit}");
    }
    // One is not the other, whatever follows it.
    let mut long = [0; Header::LEN];
    long[..Owner::LEN].copy_from_slice(&file);
    assert_eq!(Header::get(&long), None);
    assert_eq!(Owner::get(&log), None);
}

/// `bytes` with the checksum at their end made right again.
fn resealed(mut bytes: Vec<u8>) -> Vec<u8> {
    let body = bytes.len() - 4;
    let crc = longshore_crc::crc32c(&bytes[..body]).to_le_bytes();
    bytes[body..].copy_from_slice(&crc);
    bytes
}

#[test]
fn another_magic_or_format_is_not_read_even_if_it_checks() {
    let mut log = vec![0; Header::LEN];
    header().put(&mut log);
    let mut file = vec![0; Owner::LEN];
    owner().put(&mut file);
    for at in [0, 7, 8, 11] {
        let mut other = log.clone();
        other[at] ^= 0x40;
        assert_eq!(Header::get(&resealed(other)), None, "byte {at}");
        let mut foreign = file.clone();
        foreign[at] ^= 0x40;
        assert_eq!(Owner::get(&resealed(foreign)), None, "byte {at}");
    }
    assert_eq!(
        Header::get(&resealed(log)),
        Some(header()),
        "resealed as it was"
    );
    assert_eq!(Owner::get(&resealed(file)), Some(owner()));
}

#[test]
fn an_entry_is_read_back_with_what_follows_it() {
    for entry in entries() {
        let mut out = bytes(&entry);
        assert_eq!(Entry::get(&out), Some((entry, &[][..])));
        out.extend_from_slice(&[7, 8, 9]);
        assert_eq!(Entry::get(&out), Some((entry, &[7, 8, 9][..])));
    }
}

#[test]
fn entries_are_laid_out_as_written_down() {
    let [saved, mark, path, add, free, _] = entries();
    let mut kept = vec![4, 7, 0, 0, 0x0a];
    kept.extend_from_slice(&[0xef, 0xcd, 0xab, 0x00, 4, 3, 2, 1]);
    kept.extend_from_slice(&[0, 0, 1, 0, 0xef, 0xbe, 0xad, 0xde, 2, 1, 0, 0]);
    assert_eq!(bytes(&saved), kept);
    assert_eq!((saved.len(), bytes(&mark), mark.len()), (25, vec![5], 1));
    let over = Entry::Retracted { boot: [0xb7; 16] };
    let mut written = vec![6];
    written.extend_from_slice(&[0xb7; 16]);
    assert_eq!((bytes(&over), over.len()), (written.clone(), 17));
    written.push(9);
    assert_eq!(Entry::get(&written), Some((over, &[9][..])));
    assert_eq!(Entry::get(&written[..16]), None, "cut short");
    assert_eq!((bytes(&Entry::Saving), Entry::Saving.len()), (vec![7], 1));
    assert_eq!(Entry::get(&[7, 9]), Some((Entry::Saving, &[9][..])));
    let mut laid = vec![1, 7, 0, 0, 0x0a];
    laid.extend_from_slice(&[8, 7, 6, 5, 4, 3, 2, 1]);
    laid.extend_from_slice(&[0x0b, 0x0a, 6, 5, 0, 26, 0]);
    laid.extend_from_slice(b"\"etag\"a/keyContent-Type: text/plain\r\n");
    assert_eq!(bytes(&path), laid);
    assert_eq!(path.len(), 20 + 6 + 5 + 26);
    // Lines not known are written as none, of the length no lines have.
    let [.., unknown] = entries();
    assert_eq!(bytes(&unknown)[18..20], [0xff, 0xff]);
    assert_eq!(unknown.len(), 20 + 1 + 1);
    let mut added = vec![2, 7, 0, 0, 0x0a];
    added.extend_from_slice(&[0xef, 0xcd, 0xab, 0x00, 4, 3, 2, 1]);
    added.extend_from_slice(&[0, 0, 1, 0, 0xef, 0xbe, 0xad, 0xde]);
    assert_eq!(bytes(&add), added);
    assert_eq!(add.len(), 21);
    assert_eq!(bytes(&free), [3, 4, 3, 2, 1]);
    assert_eq!(free.len(), 5);
    // The longest: a path with the longest key, ETag and lines there
    // are.
    let (etag, key, heads) = ([b'e'; 96], [b'k'; 1024], [b'h'; 60 << 10]);
    let longest = Entry::Path {
        slot: 1,
        size: 1,
        origin: 1,
        etag: &etag,
        key: &key,
        heads: Some(&heads),
    };
    assert_eq!(Entry::get(&bytes(&longest)), Some((longest, &[][..])));
    // It fits a record of the smallest block with the add that follows
    // it: whatever a chunk owes the log fits a buffer that is empty.
    let room = crate::store::BLOCK_MIN as usize - RECORD_HEAD;
    assert!(longest.len() + add.len() <= room);
}

#[test]
fn an_entry_cut_short_or_of_no_kind_is_none() {
    for entry in entries() {
        let out = bytes(&entry);
        for cut in 0..out.len() {
            assert_eq!(Entry::get(&out[..cut]), None, "{entry:?} cut to {cut}");
        }
    }
    for kind in [0, 8, 0xff] {
        assert_eq!(Entry::get(&[kind, 1, 2, 3, 4, 5, 6, 7, 8, 9]), None);
    }
}

/// A record of `entries`.
fn sealed(entries: &[Entry<'_>]) -> Vec<u8> {
    let mut out = vec![0; RECORD_HEAD];
    for entry in entries {
        out.extend_from_slice(&bytes(entry));
    }
    seal(&mut out);
    out
}

#[test]
fn a_record_is_its_entries_behind_their_length_and_checksum() {
    let all = entries();
    let out = sealed(&all);
    let body = &out[RECORD_HEAD..];
    assert_eq!(out[..4], (body.len() as u32).to_le_bytes());
    assert_eq!(out[4..8], longshore_crc::crc32c(body).to_le_bytes());
    let whole = Record::Whole {
        entries: body,
        len: out.len(),
    };
    assert_eq!(record(&out, body.len()), whole);
    // What follows a record is not its own.
    let mut two = out.clone();
    two.extend_from_slice(&sealed(&all[4..5]));
    assert_eq!(record(&two, 4096), whole);
    let Record::Whole { entries: next, len } = record(&two[out.len()..], 4096) else {
        panic!("the second record");
    };
    assert_eq!((next, len), (&[3, 4, 3, 2, 1][..], RECORD_HEAD + 5));
    // And its entries come back one by one.
    let mut rest = body;
    for entry in all {
        let (read, after) = Entry::get(rest).unwrap();
        assert_eq!(read, entry);
        rest = after;
    }
    assert!(rest.is_empty());
}

#[test]
fn a_record_that_goes_on_past_the_bytes_is_cut() {
    let out = sealed(&entries());
    for cut in 0..out.len() {
        assert_eq!(record(&out[..cut], 4096), Record::Cut, "{cut} bytes");
    }
}

#[test]
fn a_record_that_does_not_check_or_has_no_such_length_is_bad() {
    let out = sealed(&entries());
    // A bit of the entries or of their checksum changed.
    for bit in 4 * 8..out.len() * 8 {
        let mut changed = out.clone();
        changed[bit / 8] ^= 1 << (bit % 8);
        assert_eq!(record(&changed, 4096), Record::Bad, "bit {bit}");
    }
    // Longer than a record may be: not read on, however many bytes follow.
    let body = out.len() - RECORD_HEAD;
    assert_eq!(record(&out, body - 1), Record::Bad);
    assert!(matches!(record(&out, body), Record::Whole { .. }));
    // No entry at all: what a run of zeros would be.
    assert_eq!(record(&[0; 64], 4096), Record::Bad);
    let mut empty = vec![0; RECORD_HEAD];
    seal(&mut empty);
    assert_eq!(empty, [0; 8]);
    assert_eq!(record(&empty, 4096), Record::Bad);
}
