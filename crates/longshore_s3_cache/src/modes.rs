// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The mode of each prefix: how what the cache holds of an object is
//! kept true to its origin.
//!
//! - `immutable`: a path once known is served without asking. An object
//!   rewritten in place around the cache is served as it was, until a
//!   fetch of one of its blocks is refused by the origin.
//! - `through`: as `immutable`, and true while every writer writes
//!   through the cache. A path kept from an earlier run is confirmed once
//!   before its first hit, since a client may have written directly
//!   while the cache was down.
//! - `ttl`: a path confirmed less than the period ago is served without
//!   asking; past it, and kept from an earlier run, it is confirmed
//!   first.
//! - `validate`: every hit is confirmed first. This saves the transfer of
//!   the body, and none of the origin's latency.
//!
//! A key under no rule is not cached: its requests are relayed.
//!
//! [`Modes`] is a table of rules, each an origin, a key prefix and a
//! mode, made once at its full size ([`ModesSizes`]) and filled at build
//! ([`Modes::load`], [`Modes::add`]). For a key, the rule of its origin
//! with the longest prefix of it decides ([`Modes::mode`]): nothing is
//! allocated to find it. [`fresh`] is what a hit decides from the mode
//! and when the path was last confirmed; [`sent_from`], which question
//! already sent a request may wait for.
//!
//! # A path kept from an earlier run
//!
//! A store that takes its disk tier back at start knows each path it
//! restores as confirmed at 0 ([`Known::confirmed_ns`]): never, by this
//! run ([`NEVER`]). [`fresh`] confirms such a path first under `ttl` and
//! `through`. A path learned when the store's clock reads 0 looks the
//! same, which costs one confirmation and never serves a stale byte.
//!
//! # The mode file
//!
//! One rule a line: `ORIGIN:PREFIX` and the mode, words separated by
//! spaces or tabs. Blank lines, and lines whose first word starts with
//! `#`, are skipped.
//!
//! ```text
//! # origin:prefix   mode
//! 0:data/           immutable
//! 0:data/live/      validate
//! 0:tables/         ttl=30s
//! 1:                through
//! ```
//!
//! The origin is its number; the prefix is the bytes a key begins with,
//! empty for the whole origin, with `%XX` for any byte (a space, `%`
//! itself). The mode is `immutable`, `through`, `validate`, or `ttl=` and
//! a period of a whole number of `ms`, `s`, `m` or `h`, not zero. A
//! prefix of one origin given twice, a word out of form, or more rules
//! than the table holds refuses the whole file, and leaves the table
//! empty.
//!
//! ```text
//! Modes::new(ModesSizes::new(rules))   once: the table, at its full size
//! modes.load(text)                     at build: the file as the program read it
//! modes.mode(origin, key)              a request's mode, or None: relay it
//! fresh(mode, confirmed_ns, now_ns)    a hit: serve, or confirm first
//! sent_from(mode, now_ns)              the oldest question it may wait for
//! ```
//!
//! [`Known::confirmed_ns`]: crate::store::Known::confirmed_ns

mod parse;

use crate::audit::Broken;
use crate::store::KEY_MOST;
pub use parse::{ModeFault, ModeFileError};

pub(crate) const COUNT: &str = "the table has more rules than it holds";
pub(crate) const ORDER: &str = "the rules are not by origin and, within one, longest prefix first";
pub(crate) const SLOTS: &str = "a rule's prefix is not in a slot of its own, within the table";
pub(crate) const TWICE: &str = "two rules are of one prefix of one origin";
pub(crate) const PERIOD: &str = "a rule keeps for a period of none";

/// When a path the store restored from an earlier run was confirmed:
/// never, by this run.
pub const NEVER: u64 = 0;

/// How what the cache holds under a prefix is kept true to the origin.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Mode {
    /// A path once known is served without asking.
    Immutable,
    /// As [`Mode::Immutable`], for objects written through the cache; a
    /// path kept from an earlier run is confirmed once first.
    Through,
    /// A path confirmed less than `period_ns` ago is served without
    /// asking; else it is confirmed first.
    Ttl {
        /// How long a confirmation holds, in nanoseconds: more than 0.
        period_ns: u64,
    },
    /// Every hit is confirmed first.
    Validate,
}

/// What a hit does.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Freshness {
    /// Serve what the cache holds, asking nothing.
    Serve,
    /// Ask the origin first whether the version held is current.
    Confirm,
}

/// What a hit on a path under `mode`, last confirmed at `confirmed_ns`,
/// does at `now_ns`, both on the store's clock. A path confirmed at
/// [`NEVER`] is confirmed first under `ttl` and `through`.
#[must_use]
pub const fn fresh(mode: Mode, confirmed_ns: u64, now_ns: u64) -> Freshness {
    let never = confirmed_ns == NEVER;
    let serve = match mode {
        Mode::Immutable => true,
        Mode::Through => !never,
        Mode::Ttl { period_ns } => !never && now_ns.saturating_sub(confirmed_ns) < period_ns,
        Mode::Validate => false,
    };
    if serve {
        Freshness::Serve
    } else {
        Freshness::Confirm
    }
}

/// The earliest time on the store's clock a question about a path may
/// have been sent for a request under `mode` at `now_ns` to wait for its
/// answer, rather than ask its own: one whose answer, as of its sending,
/// [`fresh`] would let the request serve. Any under `immutable` and
/// `through`; under `ttl` one sent within the period; none under
/// `validate` ([`u64::MAX`]), which takes only a question that waits its
/// turn, sent after the request came.
#[must_use]
pub const fn sent_from(mode: Mode, now_ns: u64) -> u64 {
    match mode {
        Mode::Immutable | Mode::Through => 0,
        // Not at `NEVER`, and less than the period ago.
        Mode::Ttl { period_ns } => now_ns.saturating_sub(period_ns).saturating_add(1),
        Mode::Validate => u64::MAX,
    }
}

/// How large a table of modes is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ModesSizes {
    rules: u32,
    prefix_max: u32,
}

impl ModesSizes {
    /// A table of `rules` rules, each prefix as long as the store's keys
    /// at most.
    #[must_use]
    pub const fn new(rules: u32) -> ModesSizes {
        ModesSizes {
            rules,
            prefix_max: KEY_MOST,
        }
    }

    /// The longest prefix a rule names.
    #[must_use]
    pub const fn with_prefix_max(mut self, prefix_max: u32) -> ModesSizes {
        self.prefix_max = prefix_max;
        self
    }

    /// The most rules the table holds.
    #[must_use]
    pub const fn rules(&self) -> u32 {
        self.rules
    }

    /// The longest prefix a rule names.
    #[must_use]
    pub const fn prefix_max(&self) -> u32 {
        self.prefix_max
    }
}

/// One rule: its origin, how long its prefix is, its mode, and the slot
/// its prefix is in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Rule {
    origin: u16,
    len: u32,
    mode: Mode,
    slot: u32,
}

const NO_RULE: Rule = Rule {
    origin: 0,
    len: 0,
    mode: Mode::Immutable,
    slot: 0,
};

/// The rules of a cache's modes. See the [module](self).
#[derive(Debug)]
pub struct Modes {
    sizes: ModesSizes,
    /// The first `count` are rules: by origin, and of one origin longest
    /// prefix first, so that the first that matches a key is the one
    /// that decides.
    rules: Box<[Rule]>,
    /// Slot `n`'s prefix at `n * prefix_max`. A rule keeps its slot when
    /// rules are put before it.
    prefixes: Box<[u8]>,
    count: u32,
}

impl Modes {
    /// An empty table of `sizes`. Allocates everything it will use.
    #[must_use]
    pub fn new(sizes: ModesSizes) -> Modes {
        let room = sizes.rules as usize * sizes.prefix_max as usize;
        Modes {
            sizes,
            rules: vec![NO_RULE; sizes.rules as usize].into_boxed_slice(),
            prefixes: vec![0; room].into_boxed_slice(),
            count: 0,
        }
    }

    /// What the table was planned with.
    #[must_use]
    pub const fn sizes(&self) -> ModesSizes {
        self.sizes
    }

    /// How many rules it has.
    #[must_use]
    pub const fn len(&self) -> u32 {
        self.count
    }

    /// Whether it has none: then nothing is cached.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Every rule gone.
    pub fn clear(&mut self) {
        self.count = 0;
    }

    /// The mode of `key` of origin `origin`: that of the rule of the
    /// origin with the longest prefix of the key. `None` under no rule:
    /// the key's requests are relayed and nothing of it is cached.
    #[must_use]
    pub fn mode(&self, origin: u16, key: &[u8]) -> Option<Mode> {
        let rules = &self.rules[..self.count as usize];
        let from = rules.partition_point(|rule| rule.origin < origin);
        let mine = rules[from..]
            .iter()
            .take_while(|rule| rule.origin == origin);
        let mut matching = mine.filter(|rule| key.starts_with(self.prefix(rule)));
        matching.next().map(|rule| rule.mode)
    }

    /// One rule more: keys of `origin` that begin with `prefix` are kept
    /// under `mode`, unless a rule of a longer prefix of them says
    /// otherwise. Refused, and nothing changed, if the table is full, the
    /// prefix longer than it holds, the period of a `ttl` none, or the
    /// origin has a rule of this prefix.
    pub fn add(&mut self, origin: u16, prefix: &[u8], mode: Mode) -> Result<(), ModeFault> {
        let slot = self.next_slot()?;
        let into = slot.get_mut(..prefix.len()).ok_or(ModeFault::Prefix)?;
        into.copy_from_slice(prefix);
        self.insert(origin, prefix.len() as u32, mode)
    }

    /// Where the next rule's prefix goes: the slot past the last.
    /// Refused if the table is full.
    fn next_slot(&mut self) -> Result<&mut [u8], ModeFault> {
        if self.count >= self.sizes.rules {
            return Err(ModeFault::Rules);
        }
        let (max, at) = (self.sizes.prefix_max as usize, self.count as usize);
        Ok(&mut self.prefixes[at * max..(at + 1) * max])
    }

    /// The rule whose prefix is the first `len` bytes of the next slot
    /// is put in its place.
    fn insert(&mut self, origin: u16, len: u32, mode: Mode) -> Result<(), ModeFault> {
        if mode == (Mode::Ttl { period_ns: 0 }) {
            return Err(ModeFault::Mode);
        }
        let new = Rule {
            origin,
            len,
            mode,
            slot: self.count,
        };
        let rules = &self.rules[..self.count as usize];
        let same = |rule: &Rule| rule.origin == origin && rule.len == len;
        if rules
            .iter()
            .any(|rule| same(rule) && self.prefix(rule) == self.prefix(&new))
        {
            return Err(ModeFault::Twice);
        }
        let at = rules.partition_point(|rule| before(rule, &new));
        let end = self.count as usize;
        self.rules.copy_within(at..end, at + 1);
        self.rules[at] = new;
        self.count += 1;
        Ok(())
    }

    /// The prefix of `rule`.
    fn prefix(&self, rule: &Rule) -> &[u8] {
        let from = rule.slot as usize * self.sizes.prefix_max as usize;
        &self.prefixes[from..from + rule.len as usize]
    }

    /// Whether the table's books agree: as many rules as it holds at
    /// most, in their order, each prefix in a slot of its own, none
    /// twice, no period of none. Meant for tests.
    pub fn audit(&self) -> Result<(), Broken> {
        match self.broken() {
            Some(what) => Err(Broken::new(what)),
            None => Ok(()),
        }
    }

    fn broken(&self) -> Option<&'static str> {
        if self.count > self.sizes.rules {
            return Some(COUNT);
        }
        let rules = &self.rules[..self.count as usize];
        for (at, rule) in rules.iter().enumerate() {
            let own = rules[..at].iter().all(|other| other.slot != rule.slot);
            if rule.slot >= self.count || rule.len > self.sizes.prefix_max || !own {
                return Some(SLOTS);
            }
            if rule.mode == (Mode::Ttl { period_ns: 0 }) {
                return Some(PERIOD);
            }
            if at > 0 && before(rule, &rules[at - 1]) {
                return Some(ORDER);
            }
            let twin = |other: &Rule| {
                other.origin == rule.origin
                    && other.len == rule.len
                    && self.prefix(other) == self.prefix(rule)
            };
            if rules[..at].iter().any(twin) {
                return Some(TWICE);
            }
        }
        None
    }
}

/// Whether `one` goes before `other`: of a lower origin, or of the same
/// with a longer prefix.
const fn before(one: &Rule, other: &Rule) -> bool {
    one.origin < other.origin || (one.origin == other.origin && one.len > other.len)
}

#[cfg(test)]
#[path = "modes_tests.rs"]
mod tests;
