// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The mode file: each form of a rule and of a mode read, and each fault
//! refused with its line, leaving the table empty.

use super::{ModeFault, ModeFileError};
use crate::modes::{Mode, Modes, ModesSizes};

const S: u64 = 1_000_000_000;

fn table() -> Modes {
    Modes::new(ModesSizes::new(4).with_prefix_max(12))
}

/// The table `text` loads into, or why it was refused and on which line.
fn load(text: &str) -> Result<Modes, (u32, ModeFault)> {
    let mut m = table();
    let loaded = m.load(text.as_bytes());
    assert_eq!(m.audit(), Ok(()));
    match loaded {
        Ok(()) => Ok(m),
        Err(why) => {
            assert!(m.is_empty(), "a file refused leaves nothing");
            Err((why.line(), why.fault()))
        }
    }
}

#[test]
fn a_file_of_every_form_is_read() {
    let text = "# origin:prefix  mode\n\
                \n\
                0:data/\timmutable\r\n\
                \t 0:data/live/   validate   \n\
                1:  through\n\
                0:t%20b%25/ ttl=30s\n";
    let m = load(text).expect("a file of every form");
    assert_eq!(m.len(), 4);
    assert_eq!(m.mode(0, b"data/live/x"), Some(Mode::Validate));
    assert_eq!(m.mode(0, b"data/x"), Some(Mode::Immutable));
    assert_eq!(m.mode(1, b"anything"), Some(Mode::Through));
    let ttl = Some(Mode::Ttl { period_ns: 30 * S });
    assert_eq!(m.mode(0, b"t b%/x"), ttl, "bytes written as %XX");
    assert_eq!(m.mode(0, b"t%20b"), None);
    assert_eq!(m.mode(0, b"other"), None);
    // A file of nothing, and of comments: no rule.
    for empty in ["", "\n\n", "# 0: immutable\n  #x\n"] {
        assert_eq!(load(empty).map(|none| none.len()), Ok(0), "{empty:?}");
    }
}

#[test]
fn a_period_is_read_in_each_unit() {
    let periods = [
        ("ttl=1ms", 1_000_000),
        ("ttl=250ms", 250_000_000),
        ("ttl=30s", 30 * S),
        ("ttl=5m", 300 * S),
        ("ttl=2h", 7_200 * S),
        ("ttl=00010s", 10 * S),
        ("ttl=5124095h", 5_124_095 * 3_600 * S),
    ];
    for (word, period_ns) in periods {
        let m = load(&format!("0:a {word}")).expect(word);
        assert_eq!(m.mode(0, b"a"), Some(Mode::Ttl { period_ns }), "{word}");
    }
    let wrong = [
        "ttl=0s",
        "ttl=0ms",
        "ttl=",
        "ttl=s",
        "ttl=10",
        "ttl=10d",
        "ttl=10S",
        "ttl=1.5s",
        "ttl=-1s",
        "ttl=5124096h",
        "ttl=99999999999999999999s",
        "ttl",
        "TTL=1s",
        "Immutable",
        "immutable,",
        "valid",
        "",
    ];
    for word in wrong {
        let line = format!("0:a {word}");
        let fault = if word.is_empty() {
            ModeFault::Line
        } else {
            ModeFault::Mode
        };
        assert_eq!(load(&line).map(|m| m.len()), Err((1, fault)), "{word:?}");
    }
}

#[test]
fn each_fault_is_told_with_its_line() {
    let refused = [
        ("0:a immutable extra", ModeFault::Line),
        ("0:a", ModeFault::Line),
        ("a immutable", ModeFault::Rule),
        (":a immutable", ModeFault::Rule),
        ("x:a immutable", ModeFault::Rule),
        ("65536:a immutable", ModeFault::Rule),
        ("000001:a immutable", ModeFault::Rule),
        ("0:a%2 immutable", ModeFault::Rule),
        ("0:a%zz immutable", ModeFault::Rule),
        ("0:1234567890123 immutable", ModeFault::Prefix),
        ("0:123456789012%33 immutable", ModeFault::Prefix),
        ("0:a immutable\n0:a validate", ModeFault::Twice),
        ("0:a immutable\n0:%61 validate", ModeFault::Twice),
        ("0:a i\n0:b i\n0:c i\n0:d i\n0:e i", ModeFault::Mode),
        (
            "0:a through\n0:b through\n0:c through\n0:d through\n0:e through",
            ModeFault::Rules,
        ),
    ];
    for (text, fault) in refused {
        let line = text.lines().count() as u32;
        let line = if fault == ModeFault::Mode { 1 } else { line };
        assert_eq!(load(text).map(|m| m.len()), Err((line, fault)), "{text:?}");
    }
    // The origin's highest number, a prefix as long as a slot, and a
    // colon within a prefix.
    let m = load("65535:123456789012 validate\n0:a:b through").expect("in form");
    assert_eq!(m.mode(65_535, b"1234567890123"), Some(Mode::Validate));
    assert_eq!(m.mode(0, b"a:bc"), Some(Mode::Through));
}

#[test]
fn a_file_refused_takes_the_place_of_one_read() {
    let mut m = table();
    assert_eq!(m.load(b"0:a immutable"), Ok(()));
    assert_eq!(m.mode(0, b"a"), Some(Mode::Immutable));
    let refused = m.load(b"0:b validate\n0:b validate");
    assert_eq!(
        refused.map_err(|e| (e.line(), e.fault())),
        Err((2, ModeFault::Twice))
    );
    assert_eq!((m.len(), m.mode(0, b"a"), m.mode(0, b"b")), (0, None, None));
    // And one read in place of one read: what it says, and nothing else.
    assert_eq!(m.load(b"0:a validate"), Ok(()));
    assert_eq!(m.load(b"0:b through"), Ok(()));
    assert_eq!(
        (m.len(), m.mode(0, b"a"), m.mode(0, b"b")),
        (1, None, Some(Mode::Through))
    );
    let error: ModeFileError = ModeFileError {
        line: 7,
        fault: ModeFault::Rules,
    };
    assert_eq!((error.line(), error.fault()), (7, ModeFault::Rules));
}
