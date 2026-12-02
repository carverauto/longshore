// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The key file changed under a running table, on the simulator.

use super::super::tests::{check, signed, FILE, READER, REGION, WRITER};
use super::super::{KeyFault, Keys, KeysConfig, KeysSizes, Refusal};
use longshore_common::io::{Completion, Completions, FileId, Io, Limits, Op, Token};
use longshore_common::sim::{Faults, SimIo};

const MS: u64 = 1_000_000;
const REREAD_MS: u64 = 200;
const TOKEN: u64 = 1 << 40;
const HEARTBEAT: u64 = 1 << 41;

struct World {
    io: SimIo,
    keys: Keys,
    file: FileId,
    out: Completions,
}

fn world(file_max: u32) -> World {
    let sizes = KeysSizes::new(4, 4)
        .with_reread_ns(REREAD_MS * MS)
        .with_token_base(TOKEN)
        .with_file_max(file_max);
    let (limits, config) = KeysConfig::plan(Limits::BASE, sizes).unwrap();
    let mut io = SimIo::new(limits.with_ops_max(limits.ops_max() + 1), 7, Faults::NONE);
    let file = io.register_file("/etc/cache/keys").unwrap();
    let keys = Keys::new(config, &limits, REGION, file);
    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
        .unwrap();
    World {
        io,
        keys,
        file,
        out: Completions::new(8),
    }
}

impl World {
    /// Run `ms` of virtual time, routing every completion.
    fn settle(&mut self, ms: u64) {
        let until = self.io.now_ns() + ms * MS;
        while self.io.now_ns() < until {
            self.io.tick(true, &mut self.out).unwrap();
            while let Some(c) = self.out.pop() {
                if c.token().get() == HEARTBEAT {
                    self.io
                        .submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                        .unwrap();
                } else {
                    assert!(self.keys.on_completion(&mut self.io, c), "unrouted {c:?}");
                }
            }
            let now = self.io.now_ns();
            self.keys.poll(&mut self.io, now);
            assert_eq!(self.keys.audit(), Ok(()));
        }
    }

    fn verify(&self, key: (&str, &str)) -> Result<(), Refusal> {
        let now = self.io.unix_secs();
        check(&self.keys, &signed(key, "GET", "/b/k", now), now).map(|_| ())
    }
}

#[test]
fn a_key_removed_from_the_file_is_refused_from_the_next_reread() {
    let mut w = world(4096);
    // No file yet: the first read fails at once, and nothing is verified.
    w.settle(50);
    assert_eq!((w.keys.counts().failures(), w.keys.is_empty()), (1, true));
    assert_eq!(
        w.keys.last_failure().map(|e| e.fault()),
        Some(KeyFault::Unread)
    );
    assert_eq!(w.verify(READER), Err(Refusal::Denied));

    w.io.set_file(w.file, Some(FILE.as_bytes()));
    w.settle(REREAD_MS + 50);
    assert_eq!((w.verify(READER), w.verify(WRITER)), (Ok(()), Ok(())));
    assert_eq!(
        (w.keys.counts().rereads(), w.keys.counts().changes()),
        (1, 1)
    );

    // An unchanged file is read again and changes nothing.
    w.settle(3 * REREAD_MS);
    assert_eq!(
        (w.keys.counts().rereads(), w.keys.counts().changes()),
        (4, 1)
    );

    // The writer is removed: refused from the next reread on, without a
    // restart.
    let only_reader = FILE.lines().take(2).collect::<Vec<_>>().join("\n");
    w.io.set_file(w.file, Some(only_reader.as_bytes()));
    assert_eq!(w.verify(WRITER), Ok(()), "until the reread");
    w.settle(REREAD_MS + 50);
    assert_eq!(
        (w.verify(READER), w.verify(WRITER)),
        (Ok(()), Err(Refusal::Denied))
    );
    assert_eq!(w.keys.counts().changes(), 2);
}

#[test]
fn a_reread_that_fails_or_does_not_parse_keeps_the_table() {
    let mut w = world(4096);
    w.io.set_file(w.file, Some(FILE.as_bytes()));
    w.settle(50);
    assert_eq!(w.verify(WRITER), Ok(()));
    let failures = w.keys.counts().failures();

    // Half written: the table is kept, and the line is named.
    w.io.set_file(
        w.file,
        Some(b"AKIDREADER secret-of-the-reader/0123456789+abcdefghij 0:r:\nAKIDHALF"),
    );
    w.settle(REREAD_MS + 50);
    assert_eq!((w.verify(READER), w.verify(WRITER)), (Ok(()), Ok(())));
    let last = w.keys.last_failure().unwrap();
    assert_eq!((last.line(), last.fault()), (2, KeyFault::Line));

    // Gone: kept.
    w.io.set_file(w.file, None);
    w.settle(REREAD_MS + 50);
    assert_eq!(w.verify(WRITER), Ok(()));

    // Longer than one read: kept, since it may have been cut short.
    let mut long = FILE.to_string();
    while long.len() < 4096 {
        long += "# padding past one read\n";
    }
    w.io.set_file(w.file, Some(long.as_bytes()));
    w.settle(REREAD_MS + 50);
    assert_eq!(w.verify(WRITER), Ok(()));
    assert_eq!(
        w.keys.last_failure().map(|e| e.fault()),
        Some(KeyFault::Unread)
    );
    assert!(w.keys.counts().failures() >= failures + 3);
    assert_eq!(w.keys.counts().changes(), 1);

    // Mended: read again.
    w.io.set_file(
        w.file,
        Some(
            FILE.lines()
                .take(2)
                .collect::<Vec<_>>()
                .join("\n")
                .as_bytes(),
        ),
    );
    w.settle(REREAD_MS + 50);
    assert_eq!(w.verify(WRITER), Err(Refusal::Denied));
}

#[test]
fn only_its_own_token_is_taken() {
    let mut w = world(4096);
    w.io.set_file(w.file, Some(FILE.as_bytes()));
    w.settle(50);
    let (rereads, failures) = (w.keys.counts().rereads(), w.keys.counts().failures());
    assert!(!w.keys.reading());
    for token in [0, TOKEN - 1, TOKEN + 1, HEARTBEAT] {
        let c = Completion::new(Token::new(token), 0);
        assert!(!w.keys.on_completion(&mut w.io, c), "{token}");
    }
    // Its own token with no read in flight is taken and changes nothing.
    assert!(w
        .keys
        .on_completion(&mut w.io, Completion::new(Token::new(TOKEN), -5)));
    assert_eq!(
        (w.keys.counts().rereads(), w.keys.counts().failures()),
        (rereads, failures)
    );
    // A read in flight is not started twice, however often it is polled.
    let now = w.io.now_ns() + REREAD_MS * MS;
    w.keys.poll(&mut w.io, now);
    assert!(w.keys.reading());
    w.keys.poll(&mut w.io, now);
    w.settle(1);
    assert!(!w.keys.reading());
    assert_eq!(w.keys.counts().rereads(), rereads + 1);
}
