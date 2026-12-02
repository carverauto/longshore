// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The table of modes: the longest prefix of a key decides, origins are
//! kept apart, a key under no rule has no mode; rules given twice and
//! past the table are refused; the books are checked after every call
//! and shown broken ones; and what a hit decides under each mode, at
//! the edges of its period.

use super::{
    fresh, Freshness, Mode, ModeFault, Modes, ModesSizes, Rule, COUNT, NEVER, ORDER, PERIOD, SLOTS,
    TWICE,
};
use hegel::generators as gs;
use hegel::TestCase;

const TTL: Mode = Mode::Ttl { period_ns: 100 };

/// A table of `rules` rules of prefixes of eight bytes at most.
fn table(rules: u32) -> Modes {
    Modes::new(ModesSizes::new(rules).with_prefix_max(8))
}

/// Rule added, and the books checked.
fn add(m: &mut Modes, origin: u16, prefix: &[u8], mode: Mode) -> Result<(), ModeFault> {
    let added = m.add(origin, prefix, mode);
    assert_eq!(m.audit(), Ok(()));
    added
}

#[test]
fn the_longest_prefix_decides() {
    let mut m = table(8);
    assert_eq!(add(&mut m, 0, b"data/", Mode::Immutable), Ok(()));
    assert_eq!(add(&mut m, 0, b"data/liv", Mode::Validate), Ok(()));
    assert_eq!(add(&mut m, 0, b"d", TTL), Ok(()));
    assert_eq!(m.mode(0, b"data/live/x"), Some(Mode::Validate));
    assert_eq!(m.mode(0, b"data/old/x"), Some(Mode::Immutable));
    assert_eq!(m.mode(0, b"data/"), Some(Mode::Immutable));
    assert_eq!(m.mode(0, b"data"), Some(TTL));
    assert_eq!(m.mode(0, b"dx"), Some(TTL));
    // The order rules are added in decides nothing.
    let mut other = table(8);
    assert_eq!(add(&mut other, 0, b"d", TTL), Ok(()));
    assert_eq!(add(&mut other, 0, b"data/liv", Mode::Validate), Ok(()));
    assert_eq!(add(&mut other, 0, b"data/", Mode::Immutable), Ok(()));
    for key in [&b"data/live/x"[..], b"data/old/x", b"data", b"dx", b"e"] {
        assert_eq!(other.mode(0, key), m.mode(0, key), "{key:?}");
    }
}

#[test]
fn a_key_under_no_rule_has_no_mode() {
    let mut m = table(4);
    assert_eq!(m.mode(0, b"anything"), None, "an empty table");
    assert!(m.is_empty());
    assert_eq!(add(&mut m, 0, b"data/", Mode::Immutable), Ok(()));
    for key in [&b"data"[..], b"Data/x", b"", b"tables/data/x"] {
        assert_eq!(m.mode(0, key), None, "{key:?}");
    }
    // The empty prefix is the whole origin.
    assert_eq!(add(&mut m, 0, b"", Mode::Through), Ok(()));
    assert_eq!(m.mode(0, b""), Some(Mode::Through));
    assert_eq!(m.mode(0, b"data"), Some(Mode::Through));
    assert_eq!(m.mode(0, b"data/x"), Some(Mode::Immutable));
}

#[test]
fn origins_are_kept_apart() {
    let mut m = table(8);
    assert_eq!(add(&mut m, 2, b"a/", Mode::Validate), Ok(()));
    assert_eq!(add(&mut m, 0, b"a/", Mode::Immutable), Ok(()));
    assert_eq!(add(&mut m, 1, b"", TTL), Ok(()));
    assert_eq!(add(&mut m, 0, b"a/b", Mode::Through), Ok(()));
    assert_eq!(m.mode(0, b"a/x"), Some(Mode::Immutable));
    assert_eq!(m.mode(0, b"a/bc"), Some(Mode::Through));
    assert_eq!(
        m.mode(1, b"a/bc"),
        Some(TTL),
        "a longer prefix of another origin"
    );
    assert_eq!(m.mode(2, b"a/bc"), Some(Mode::Validate));
    assert_eq!(m.mode(2, b"b"), None);
    assert_eq!(m.mode(3, b"a/x"), None, "an origin with no rule");
    assert_eq!(m.len(), 4);
}

#[test]
fn a_prefix_given_twice_is_refused() {
    let mut m = table(8);
    assert_eq!(add(&mut m, 0, b"a/", Mode::Immutable), Ok(()));
    assert_eq!(add(&mut m, 0, b"a/", Mode::Validate), Err(ModeFault::Twice));
    assert_eq!(
        add(&mut m, 0, b"a/", Mode::Immutable),
        Err(ModeFault::Twice)
    );
    assert_eq!((m.len(), m.mode(0, b"a/x")), (1, Some(Mode::Immutable)));
    // Of another origin, of another length, or of other bytes of the
    // same length, it is another prefix.
    assert_eq!(add(&mut m, 1, b"a/", Mode::Validate), Ok(()));
    assert_eq!(add(&mut m, 0, b"a", Mode::Validate), Ok(()));
    assert_eq!(add(&mut m, 0, b"b/", Mode::Validate), Ok(()));
    assert_eq!(add(&mut m, 0, b"", Mode::Validate), Ok(()));
    assert_eq!(add(&mut m, 0, b"", Mode::Through), Err(ModeFault::Twice));
    assert_eq!(m.len(), 5);
}

#[test]
fn the_table_holds_what_it_was_planned_for() {
    let mut m = table(3);
    for (n, prefix) in [&b"a"[..], b"b", b"c"].into_iter().enumerate() {
        assert_eq!(add(&mut m, 0, prefix, Mode::Immutable), Ok(()), "{n}");
    }
    assert_eq!(add(&mut m, 0, b"d", Mode::Immutable), Err(ModeFault::Rules));
    assert_eq!((m.len(), m.mode(0, b"d")), (3, None));
    // A prefix as long as a slot, and one longer.
    let mut slot = table(2);
    assert_eq!(add(&mut slot, 0, b"12345678", Mode::Immutable), Ok(()));
    assert_eq!(add(&mut slot, 0, b"123456789", TTL), Err(ModeFault::Prefix));
    assert_eq!(slot.mode(0, b"123456789"), Some(Mode::Immutable));
    assert_eq!(
        add(&mut slot, 0, b"x", Mode::Ttl { period_ns: 0 }),
        Err(ModeFault::Mode)
    );
    assert_eq!(slot.len(), 1);
    // None at all: every key is relayed.
    let none = table(0);
    assert_eq!((none.mode(0, b""), none.audit()), (None, Ok(())));
    // Cleared, the table holds as many again.
    let mut cleared = table(1);
    assert_eq!(add(&mut cleared, 0, b"a", Mode::Immutable), Ok(()));
    cleared.clear();
    assert_eq!((cleared.len(), cleared.mode(0, b"a")), (0, None));
    assert_eq!(add(&mut cleared, 0, b"b", Mode::Validate), Ok(()));
    assert_eq!(cleared.mode(0, b"b"), Some(Mode::Validate));
}

/// What the check says of a table of four rules after `change`.
fn after(change: impl FnOnce(&mut Modes)) -> Option<&'static str> {
    let mut m = table(5);
    for (origin, prefix) in [(0, &b"ab"[..]), (0, b"a"), (1, b"ab"), (1, b"")] {
        assert_eq!(m.add(origin, prefix, TTL), Ok(()));
    }
    change(&mut m);
    m.audit().err().map(|broken| broken.what())
}

#[test]
fn broken_books_are_found() {
    assert_eq!(after(|_| {}), None);
    assert_eq!(after(|m| m.count = 6), Some(COUNT));
    let rule = |m: &mut Modes, at: usize, change: fn(&mut Rule)| change(&mut m.rules[at]);
    assert_eq!(after(|m| rule(m, 2, |r| r.slot = 4)), Some(SLOTS));
    assert_eq!(after(|m| rule(m, 2, |r| r.slot = 0)), Some(SLOTS));
    assert_eq!(after(|m| rule(m, 2, |r| r.len = 9)), Some(SLOTS));
    let none = |r: &mut Rule| r.mode = Mode::Ttl { period_ns: 0 };
    assert_eq!(after(|m| rule(m, 1, none)), Some(PERIOD));
    // A shorter prefix before a longer one, a later origin before an
    // earlier one.
    assert_eq!(after(|m| m.rules.swap(0, 1)), Some(ORDER));
    assert_eq!(after(|m| m.rules.swap(1, 2)), Some(ORDER));
    // `ab` of origin 1 written as origin 0's, out of its place; and in
    // its place, which is the place of a rule of that prefix already:
    // `a` of origin 0 made `ab`.
    assert_eq!(after(|m| rule(m, 2, |r| r.origin = 0)), Some(ORDER));
    let twin = |m: &mut Modes| {
        let from = m.rules[1].slot as usize * 8;
        m.prefixes[from..from + 2].copy_from_slice(b"ab");
        m.rules[1].len = 2;
    };
    assert_eq!(after(twin), Some(TWICE));
}

#[test]
fn a_hit_serves_or_confirms_as_its_mode_says() {
    use Freshness::{Confirm, Serve};
    let at = |mode, confirmed, now| fresh(mode, confirmed, now);
    for now in [1, 50, u64::MAX] {
        assert_eq!(at(Mode::Immutable, 1, now), Serve);
        assert_eq!(at(Mode::Immutable, NEVER, now), Serve, "kept from before");
        assert_eq!(at(Mode::Through, 1, now), Serve);
        assert_eq!(at(Mode::Through, NEVER, now), Confirm, "kept from before");
        assert_eq!(at(Mode::Validate, now, now), Confirm);
        assert_eq!(at(Mode::Validate, NEVER, now), Confirm);
    }
    // Within the period, and at its end.
    assert_eq!(at(TTL, 1_000, 1_000), Serve);
    assert_eq!(at(TTL, 1_000, 1_099), Serve);
    assert_eq!(at(TTL, 1_000, 1_100), Confirm);
    assert_eq!(at(TTL, 1_000, u64::MAX), Confirm);
    assert_eq!(at(TTL, NEVER, 1), Confirm, "kept from before");
    assert_eq!(at(TTL, NEVER, 99), Confirm, "kept from before, early");
    // Confirmed later than the clock reads: within its period.
    assert_eq!(at(TTL, 1_000, 10), Serve);
    let long = Mode::Ttl {
        period_ns: u64::MAX,
    };
    assert_eq!(at(long, 1, u64::MAX), Serve);
    assert_eq!(at(long, 1, u64::MAX - 1), Serve);
}

/// The mode a plain model gives `key`: of the rules of its origin whose
/// prefix it begins with, the longest one's.
fn model(rules: &[(u16, Vec<u8>, Mode)], origin: u16, key: &[u8]) -> Option<Mode> {
    let matching = rules
        .iter()
        .filter(|(o, prefix, _)| *o == origin && key.starts_with(prefix));
    matching
        .max_by_key(|(_, prefix, _)| prefix.len())
        .map(|(_, _, mode)| *mode)
}

/// A short word of `a`, `b` and `/`.
fn word(tc: &TestCase, most: usize) -> Vec<u8> {
    let len = tc.draw(gs::integers::<usize>().min_value(0).max_value(most));
    let byte = || tc.draw(gs::sampled_from(vec![b'a', b'b', b'/']));
    (0..len).map(|_| byte()).collect()
}

#[hegel::test(derandomize = true, database = None::<String>)]
fn the_mode_of_a_key_is_what_a_model_says(tc: TestCase) {
    let capacity = tc.draw(gs::integers::<u32>().min_value(0).max_value(12));
    let mut m = table(capacity);
    let mut rules: Vec<(u16, Vec<u8>, Mode)> = Vec::new();
    let modes = vec![Mode::Immutable, Mode::Through, TTL, Mode::Validate];
    for _ in 0..tc.draw(gs::integers::<u32>().min_value(0).max_value(16)) {
        let origin = tc.draw(gs::integers::<u16>().min_value(0).max_value(2));
        let prefix = word(&tc, 4);
        let mode = tc.draw(gs::sampled_from(modes.clone()));
        let twice = rules.iter().any(|(o, p, _)| *o == origin && *p == prefix);
        let wanted = match (twice, rules.len() as u32 >= capacity) {
            (_, true) => Err(ModeFault::Rules),
            (true, false) => Err(ModeFault::Twice),
            (false, false) => Ok(()),
        };
        assert_eq!(add(&mut m, origin, &prefix, mode), wanted);
        if wanted.is_ok() {
            rules.push((origin, prefix, mode));
        }
        assert_eq!(m.len() as usize, rules.len());
        for _ in 0..4 {
            let of = tc.draw(gs::integers::<u16>().min_value(0).max_value(3));
            let key = word(&tc, 6);
            assert_eq!(m.mode(of, &key), model(&rules, of, &key), "{key:?}");
        }
    }
}
