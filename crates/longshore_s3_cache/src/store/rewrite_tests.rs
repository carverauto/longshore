// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A rewrite of the log on a store that is run by hand: when one is
//! begun, and what the check at rest says of books a rewrite never
//! leaves.

use crate::store::check::{REWRITE, STOP};
use crate::store::logfile::Stop;
use crate::store::relog::Phase;
use crate::store::tier::{DiskState, Job};
use crate::store::{Clock, DiskFiles, Store, StoreConfig, StoreSizes, BLOCK_MIN};
use longshore_common::io::extents::Extents;
use longshore_common::io::{Completions, Io, Limits};
use longshore_common::sim::{DiskConfig, Faults, SimIo};

/// A store with a disk tier of four chunks and a log, ready, at rest,
/// with nothing cached. Its log is rewritten past a byte: it is not
/// begun yet, for the test to say when.
fn store() -> (Store<Clock>, Extents, SimIo) {
    let sizes = StoreSizes::new(4, 4)
        .with_block(BLOCK_MIN)
        .with_key_max(8)
        .with_disk(4, 1)
        .with_disk_ops(2, 2)
        .with_log()
        .with_log_most(1);
    let before = Limits::BASE.with_small_buffer_size(1024);
    let (limits, config) = StoreConfig::plan(before, sizes).unwrap();
    let (mut s, mut x) = (Store::new(config, &limits), config.extents(&limits));
    let mut io = SimIo::new(limits, 1, Faults::NONE);
    io.setup_disk(
        DiskConfig::BASE
            .with_max_files(8)
            .with_max_dirs(1)
            .with_max_bytes_per_file(1 << 20)
            .with_max_name_len(32)
            .with_sector_size(4096),
    );
    // No rewrite while the store starts.
    s.tier.as_mut().unwrap().log.as_mut().unwrap().re.at = u64::MAX;
    let files = DiskFiles::new(&["/drive.cache"]).with_log("/tier.log", [1; 16], [2; 16]);
    s.open_disk(&mut io, &mut x, &files).unwrap();
    let _: u32 = rest(&mut s, &mut x, &mut io);
    assert_eq!(s.disk_state(), DiskState::Ready);
    (s, x, io)
}

/// Run the store until it is at rest; the ticks that took.
fn rest(s: &mut Store<Clock>, x: &mut Extents, io: &mut SimIo) -> u32 {
    let mut out = Completions::new(16);
    s.poll(io, x);
    for ticks in 0..1_000 {
        if s.at_rest() {
            while s.next_event().is_some() {}
            return ticks;
        }
        io.tick(true, &mut out).unwrap();
        while let Some(c) = out.pop() {
            assert!(s.on_completion(io, x, c));
        }
        s.poll(io, x);
    }
    panic!("a store that never comes to rest");
}

fn re(s: &mut Store<Clock>) -> &mut crate::store::relog::Relog {
    &mut s.tier.as_mut().unwrap().log.as_mut().unwrap().re
}

#[test]
fn a_log_past_its_bound_is_rewritten_and_the_next_is_due_when_it_has_doubled() {
    let (mut s, mut x, mut io) = store();
    let before = s.log_bytes();
    assert_eq!((before, s.log_rewriting()), (64, false));
    re(&mut s).at = 1;
    s.poll(&mut io, &mut x);
    assert!(s.log_rewriting() && !s.at_rest());
    assert!(
        rest(&mut s, &mut x, &mut io) >= 3,
        "its making, its header, its rename"
    );
    assert!(!s.log_rewriting());
    assert_eq!(s.counts().log_rewrites(), 1);
    // The new log of a tier that keeps nothing is its header; the next
    // rewrite is due at twice that, which is past the bound.
    assert_eq!((s.log_bytes(), re(&mut s).at), (64, 128));
    let log = s.tier.as_ref().unwrap().log.as_ref().unwrap();
    assert_eq!(
        (log.seq, log.re.attempt),
        (2, 2),
        "the log has the number of its rewrite"
    );
}

#[test]
fn rewrites_in_a_row_leave_no_old_log_behind() {
    // Each rewrite syncs the log's directory once the new log is the log:
    // the log it replaced is gone, and the disk, with room for eight
    // files, has room for the next.
    let (mut s, mut x, mut io) = store();
    for n in 1..=20 {
        re(&mut s).at = 1;
        let _: u32 = rest(&mut s, &mut x, &mut io);
        assert_eq!(re(&mut s).phase, Phase::Idle, "rewrite {n} is over");
        assert_eq!(
            (s.counts().log_rewrites(), s.counts().log_rewrites_failed()),
            (n, 0),
            "rewrite {n}"
        );
        assert!(s.tier.as_ref().unwrap().log.as_ref().unwrap().dir.is_none());
    }
    assert_eq!(s.disk_state(), DiskState::Ready);
}

#[test]
fn a_rewrite_is_begun_only_by_a_tier_that_runs_and_has_numbers_left() {
    let begun = |change: &dyn Fn(&mut Store<Clock>)| {
        let (mut s, mut x, mut io) = store();
        re(&mut s).at = 1;
        change(&mut s);
        s.poll(&mut io, &mut x);
        s.log_rewriting()
    };
    assert!(begun(&|_| {}));
    // Shorter than where the next is due, by a byte.
    assert!(!begun(&|s| re(s).at = 65));
    assert!(begun(&|s| re(s).at = 64));
    // A log that is never rewritten; a stop under way; a tier that
    // takes no more blocks.
    assert!(!begun(&|s| re(s).most = 0));
    assert!(!begun(&|s| s
        .tier
        .as_mut()
        .unwrap()
        .log
        .as_mut()
        .unwrap()
        .stop = Stop::Saving));
    assert!(!begun(
        &|s| s.tier.as_mut().unwrap().state = DiskState::ReadOnly
    ));
    // Each rewrite takes a number, and there is a last one.
    assert!(begun(&|s| re(s).attempt = u32::MAX - 1));
    assert!(!begun(&|s| re(s).attempt = u32::MAX));
}

#[test]
fn a_rewrite_given_up_is_tried_again_when_the_log_has_grown_by_a_quarter_of_its_bound() {
    let (mut s, _, _) = store();
    re(&mut s).most = 400;
    s.rewrite_failed();
    assert_eq!(
        (re(&mut s).at, s.counts().log_rewrites_failed()),
        (64 + 100, 1)
    );
    // A bound of less than four bytes: when it has grown at all.
    re(&mut s).most = 3;
    s.rewrite_failed();
    assert_eq!((re(&mut s).at, s.counts().log_rewrites_failed()), (65, 2));
}

#[test]
fn a_rewrite_given_up_while_its_file_is_made_closes_the_file_when_it_is() {
    let (mut s, mut x, mut io) = store();
    re(&mut s).at = 1;
    s.poll(&mut io, &mut x);
    assert_eq!(re(&mut s).phase, Phase::Open);
    s.rewrite_give_up(&mut io, &mut x);
    assert_eq!(re(&mut s).phase, Phase::Unmade, "its making is in flight");
    assert!(!s.at_rest());
    s.rewrite_give_up(&mut io, &mut x);
    assert_eq!(s.counts().log_rewrites_failed(), 1, "given up once");
    // No rewrite while this one ends.
    re(&mut s).at = u64::MAX;
    let _: u32 = rest(&mut s, &mut x, &mut io);
    assert_eq!((re(&mut s).phase, re(&mut s).file), (Phase::Idle, None));
    // The file was closed: the next rewrite has a file to open.
    re(&mut s).at = 1;
    s.poll(&mut io, &mut x);
    let _: u32 = rest(&mut s, &mut x, &mut io);
    assert_eq!(s.counts().log_rewrites(), 1);
    assert_eq!(s.counts().log_rewrites_failed(), 1);
}

/// What the check says of the store after `change`.
fn after(change: impl FnOnce(&mut Store<Clock>)) -> Option<&'static str> {
    let (mut s, x, _io) = store();
    change(&mut s);
    s.audit(&x, &[]).err().map(|b| b.what())
}

#[test]
fn a_new_log_names_no_chunk_the_log_in_use_does_not() {
    assert_eq!(after(|_| {}), None);
    let passed = |s: &mut Store<Clock>, phase| {
        re(s).phase = phase;
        s.tier.as_mut().unwrap().disk.passed = 2;
    };
    assert_eq!(after(|s| passed(s, Phase::Base)), None);
    // Told to the new log, and not to the one in use.
    let ahead = |s: &mut Store<Clock>| {
        passed(s, Phase::Base);
        s.tier.as_mut().unwrap().disk.chunks[1].based = true;
    };
    assert_eq!(after(ahead), Some(REWRITE));
    // Told to the one in use only: counted, or the books are wrong.
    let apart = |s: &mut Store<Clock>, counted| {
        passed(s, Phase::Level);
        let disk = &mut s.tier.as_mut().unwrap().disk;
        (disk.chunks[1].logged, disk.unbased) = (true, counted);
    };
    assert_eq!(after(|s| apart(s, 1)), None);
    assert_eq!(after(|s| apart(s, 0)), Some(REWRITE));
    assert_eq!(after(|s| apart(s, 2)), Some(REWRITE));
    // Beyond the cursor nothing is counted, and nothing is looked at.
    let beyond = |s: &mut Store<Clock>| {
        passed(s, Phase::Base);
        let disk = &mut s.tier.as_mut().unwrap().disk;
        (disk.chunks[3].logged, disk.chunks[2].based) = (true, true);
    };
    assert_eq!(after(beyond), None);
}

#[test]
fn the_cursor_is_at_the_start_unless_a_rewrite_goes_over_the_table() {
    for phase in [
        Phase::Idle,
        Phase::Open,
        Phase::Head,
        Phase::Unmade,
        Phase::Drop,
    ] {
        let astray = |s: &mut Store<Clock>| {
            re(s).phase = phase;
            s.tier.as_mut().unwrap().disk.passed = 1;
        };
        assert_eq!(after(astray), Some(REWRITE), "{phase:?}");
    }
    // Through the table, and every record to both: nobody keeps count
    // of what each was told.
    for phase in [Phase::Both, Phase::Rename, Phase::Swap] {
        let both = |s: &mut Store<Clock>| {
            re(s).phase = phase;
            let disk = &mut s.tier.as_mut().unwrap().disk;
            (disk.passed, disk.chunks[0].logged) = (4, true);
        };
        assert_eq!(after(both), None, "{phase:?}");
    }
}

#[test]
fn a_new_log_appends_one_record_of_its_own_at_a_time() {
    let jobs = |s: &mut Store<Clock>, n: usize| {
        for job in &mut s.tier.as_mut().unwrap().jobs[..n] {
            *job = Job::Rebase;
        }
    };
    assert_eq!(after(|s| jobs(s, 1)), None);
    assert_eq!(after(|s| jobs(s, 2)), Some(REWRITE));
}

#[test]
fn a_planned_stop_syncs_only_what_is_all_there() {
    let syncing = |s: &mut Store<Clock>, stop, waits: bool| {
        let tier = s.tier.as_mut().unwrap();
        tier.log.as_mut().unwrap().stop = stop;
        if waits {
            assert!(tier.wanted.push(7));
        }
    };
    let steps = [
        Stop::File(0),
        Stop::LogSync,
        Stop::DirOpen(0),
        Stop::DirSync(0),
        Stop::DirClose(0),
        Stop::Mark,
        Stop::MarkSync,
    ];
    for stop in steps {
        assert_eq!(after(|s| syncing(s, stop, false)), None, "{stop:?}");
        assert_eq!(after(|s| syncing(s, stop, true)), Some(STOP), "{stop:?}");
    }
    // While it still writes, and when it is over, a block may wait.
    for stop in [
        Stop::No,
        Stop::Saving,
        Stop::Draining,
        Stop::Done,
        Stop::Failed,
    ] {
        assert_eq!(after(|s| syncing(s, stop, true)), None, "{stop:?}");
    }
}
