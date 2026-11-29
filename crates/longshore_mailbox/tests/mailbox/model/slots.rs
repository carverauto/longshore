// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `loom` model tests for `Pool`, `SlotWaiter`, `Cells`, `CallFuture`, and
//! `detach` / closing answer order.
//!
//! Each test records every call it makes and what it got, and fails unless
//! some order of those calls, each run alone on the sequential spec
//! (`seq_slots.rs`), gives every result observed. A `call` is recorded as
//! two operations spanning it, on its thread and on a shadow thread: its
//! send, and its wait for the answer.

#![cfg(longshore_model)]

use super::history::History;
use super::model;
use super::seq_slots::Slots;
use longshore_common::io::Token;
use longshore_mailbox::{mailbox_parked, Config, Recv, SlotWaiter};

#[cfg(test)]
#[path = "slots_record.rs"]
mod record;
use record::*;

#[test]
fn slots_two_waiters_on_one_slot() {
    let _: usize = model(2, || {
        let h: H<u32, u32> = History::new(Slots::new(1, 1, 1));
        let cfg = Config::new(1, 1, 2, Token::new(1));
        let (tx1, mut rx) = mailbox_parked::<u32, u32>(cfg);
        let tx2 = clone_sender(&h, 0, 0, &tx1);

        let (a, b) = (h.clone(), h.clone());
        let h1 = loom::thread::spawn(move || {
            let r = call(&a, 1, 0, &tx1, |s| s + 1, 0, Wait::Blocking);
            drop_sender(&a, 1, 0, tx1);
            r
        });
        let h2 = loom::thread::spawn(move || {
            let r = call(&b, 2, 0, &tx2, |s| s + 10, 0, Wait::Blocking);
            drop_sender(&b, 2, 0, tx2);
            r
        });

        while let Recv::Message(v) = recv(&h, 0, 0, &mut rx) {
            assert_eq!(answer(&h, 0, 0, &mut rx, 0, v * 2), None);
        }

        assert_eq!(h1.join().unwrap(), 2);
        assert_eq!(h2.join().unwrap(), 20);
        h.assert_consistent();
    });
}

#[test]
fn slots_future_and_blocking_caller() {
    let _: usize = model(2, || {
        let h: H<u32, u32> = History::new(Slots::new(1, 1, 1));
        let cfg = Config::new(1, 1, 2, Token::new(1));
        let (tx1, mut rx) = mailbox_parked::<u32, u32>(cfg);
        let tx2 = clone_sender(&h, 0, 0, &tx1);

        let (a, b) = (h.clone(), h.clone());
        let h1 = loom::thread::spawn(move || {
            let r = call(&a, 1, 0, &tx1, |_| 5, 0, Wait::Future);
            drop_sender(&a, 1, 0, tx1);
            r
        });
        let h2 = loom::thread::spawn(move || {
            let r = call(&b, 2, 0, &tx2, |_| 6, 0, Wait::Blocking);
            drop_sender(&b, 2, 0, tx2);
            r
        });

        while let Recv::Message(v) = recv(&h, 0, 0, &mut rx) {
            assert_eq!(answer(&h, 0, 0, &mut rx, 0, v + 100), None);
        }

        assert_eq!(h1.join().unwrap(), 105);
        assert_eq!(h2.join().unwrap(), 106);
        h.assert_consistent();
    });
}

#[test]
fn slots_detach_frees_slot_before_returning_tag() {
    let _: usize = model(2, || {
        // Mailbox 0 is the first part's; mailbox 1 the single-waiter check's.
        let h: H<(u32, u32), u32> = History::new(Slots::new(2, 1, 1));
        let cfg = Config::new(1, 1, 2, Token::new(1));
        let (tx1, mut rx) = mailbox_parked::<(u32, u32), u32>(cfg);
        let tx2 = clone_sender(&h, 0, 0, &tx1);

        // Caller 1 acquires slot 0, sends with tag 77, and detaches.
        let mut w1 = SlotWaiter::new();
        let Some(s0) = poll_one(&h, 0, 0, &mut w1, &tx1, Open::Mailbox) else {
            panic!("slot 0");
        };
        send_slot(&h, 0, 0, &tx1, s0, Some(77), (s0, 1)).unwrap();
        assert_eq!(detach(&h, 0, 0, &tx1, s0), None);

        // Caller 2 waits on the single slot; it can only get slot 0 after receiver frees it.
        let a = h.clone();
        let t = loom::thread::spawn(move || {
            let ans = call(&a, 1, 0, &tx2, |s| (s, 2), 999, Wait::Blocking);
            assert_eq!(ans, 200);
            drop_sender(&a, 1, 0, tx2);
        });

        let Recv::Message((slot0, _)) = recv(&h, 0, 0, &mut rx) else {
            panic!("msg 1");
        };
        assert_eq!(answer(&h, 0, 0, &mut rx, slot0, 100), Some(77));

        let Recv::Message((slot1, _)) = recv(&h, 0, 0, &mut rx) else {
            panic!("msg 2");
        };
        assert_eq!(answer(&h, 0, 0, &mut rx, slot1, 200), None);
        drop_sender(&h, 0, 0, tx1);
        assert_eq!(recv(&h, 0, 0, &mut rx), Recv::Closed);
        t.join().unwrap();

        // Single-waiter check: pool.give(slot) has already executed by the time
        // answer() returns Some(tag).
        let (tx_single, mut rx_single) = mailbox_parked::<(u32, u32), u32>(cfg);
        let Some(s) = poll_one(&h, 0, 1, &mut w1, &tx_single, Open::Mailbox) else {
            panic!("slot");
        };
        send_slot(&h, 0, 1, &tx_single, s, Some(88), (s, 0)).unwrap();
        assert_eq!(detach(&h, 0, 1, &tx_single, s), None);
        let Recv::Message((s_rx, _)) = recv(&h, 0, 1, &mut rx_single) else {
            panic!("msg");
        };
        assert_eq!(answer(&h, 0, 1, &mut rx_single, s_rx, 1), Some(88));
        assert_eq!(
            poll_take(&h, 0, 1, &rx_single),
            Some(s_rx),
            "slot must be returned to pool before tag is returned"
        );
        h.assert_consistent();
    });
}

#[test]
fn slots_close_answers_first_then_unanswered_without_overwriting() {
    let _: usize = model(1, || {
        let h: H<(u32, u32), Result<u32, ()>> = History::new(Slots::new(1, 4, 4));
        let cfg = Config::new(4, 4, 4, Token::new(1));
        let (tx1, mut rx) = mailbox_parked::<(u32, u32), Result<u32, ()>>(cfg);
        let tx2 = clone_sender(&h, 0, 0, &tx1);

        // Slot 0: sent & answered BEFORE close; uncollected answer preserved.
        let mut w0 = SlotWaiter::new();
        let Some(s0) = poll_one(&h, 0, 0, &mut w0, &tx1, Open::Mailbox) else {
            panic!("slot 0");
        };
        send_slot(&h, 0, 0, &tx1, s0, None, (s0, 10)).unwrap();
        let Recv::Message((slot0, val)) = recv(&h, 0, 0, &mut rx) else {
            panic!("msg 0");
        };
        assert_eq!(answer(&h, 0, 0, &mut rx, slot0, Ok(val)), None);

        // Slot 2 (taken as next free slot): sent with tag 55 & detached before close.
        let mut w2 = SlotWaiter::new();
        let Some(s2) = poll_one(&h, 0, 0, &mut w2, &tx1, Open::Mailbox) else {
            panic!("slot 2");
        };
        send_slot(&h, 0, 0, &tx1, s2, Some(55), (s2, 30)).unwrap();
        assert_eq!(detach(&h, 0, 0, &tx1, s2), None);
        assert!(matches!(recv(&h, 0, 0, &mut rx), Recv::Message(_)));

        let a = h.clone();
        let t = loom::thread::spawn(move || {
            let r = call(&a, 1, 0, &tx2, |s| (s, 20), Err(()), Wait::PollThenBlock);
            drop_sender(&a, 1, 0, tx2);
            r
        });

        let (_, detached_tags) = close(&h, 0, 0, &mut rx, &Err(()));
        assert_eq!(t.join().unwrap(), Err(()));
        assert_eq!(detached_tags, vec![55]);
        // Before collecting slot0, detached s2 (plus idle/h's slot) are all in pool.
        let mut freed = Vec::new();
        for i in 0..3 {
            let Some(s) = poll_one(&h, 0, 0, &mut SlotWaiter::new(), &tx1, Open::Always) else {
                panic!("expected free slot #{i}");
            };
            assert_ne!(s, slot0);
            freed.push(s);
        }
        assert!(freed.contains(&s2));
        for s in freed {
            give(&h, 0, 0, &tx1, s);
        }
        assert_eq!(poll_answer(&h, 0, 0, &tx1, slot0, true), Some(Ok(10)));
        // Idle slot 3 was never sent, so it remains unanswered.
        assert_eq!(poll_answer(&h, 0, 0, &tx1, 3, false), None);
        h.assert_consistent();
    });
}

#[test]
fn slots_poll_many_races_give_and_stop() {
    let _: usize = model(2, || {
        let h: H<u32, u32> = History::new(Slots::new(2, 1, 1));
        let cfg = Config::new(1, 1, 2, Token::new(1));
        let (tx0, mut rx0) = mailbox_parked::<u32, u32>(cfg);
        let (tx1, mut rx1) = mailbox_parked::<u32, u32>(cfg);

        let mut w_init = SlotWaiter::new();
        let Some(s0) = poll_one(&h, 0, 0, &mut w_init, &tx0, Open::Mailbox) else {
            panic!("tx0 slot");
        };
        let Some(s1) = poll_one(&h, 0, 1, &mut w_init, &tx1, Open::Mailbox) else {
            panic!("tx1 slot");
        };

        let tx0_give = clone_sender(&h, 0, 0, &tx0);
        let a = h.clone();
        let h_give = loom::thread::spawn(move || {
            give(&a, 1, 0, &tx0_give, s0);
            drop_sender(&a, 1, 0, tx0_give);
        });

        let tx0_stop = clone_sender(&h, 0, 0, &tx0);
        let tx1_stop = clone_sender(&h, 0, 1, &tx1);
        let b = h.clone();
        let h_stop = loom::thread::spawn(move || {
            stop(&b, 2, 0, &tx0_stop);
            stop(&b, 2, 1, &tx1_stop);
            drop_sender(&b, 2, 0, tx0_stop);
            drop_sender(&b, 2, 1, tx1_stop);
        });

        let res = poll_many(&h, 0, &tx0, &tx1);

        h_give.join().unwrap();
        h_stop.join().unwrap();
        assert!(tx0.is_closed());
        assert!(tx1.is_closed());

        if let Some((idx, slot)) = res {
            assert_eq!(idx, 0);
            assert_eq!(slot, s0);
            give(&h, 0, 0, &tx0, slot);
        }
        give(&h, 0, 1, &tx1, s1);
        let _: (Vec<Recv<u32>>, Vec<u32>) = close(&h, 0, 0, &mut rx0, &0);
        let _: (Vec<Recv<u32>>, Vec<u32>) = close(&h, 0, 1, &mut rx1, &0);
        h.assert_consistent();
    });
}

#[test]
fn slots_poll_one_races_stop_and_give() {
    let _: usize = model(2, || {
        let h: H<u32, u32> = History::new(Slots::new(1, 1, 1));
        let cfg = Config::new(1, 1, 2, Token::new(1));
        let (tx, mut rx) = mailbox_parked::<u32, u32>(cfg);
        let mut w_init = SlotWaiter::new();
        let Some(s0) = poll_one(&h, 0, 0, &mut w_init, &tx, Open::Mailbox) else {
            panic!("slot 0");
        };

        let tx_give = clone_sender(&h, 0, 0, &tx);
        let a = h.clone();
        let h_give = loom::thread::spawn(move || {
            give(&a, 1, 0, &tx_give, s0);
            drop_sender(&a, 1, 0, tx_give);
        });
        let tx_stop = clone_sender(&h, 0, 0, &tx);
        let b = h.clone();
        let h_stop = loom::thread::spawn(move || {
            stop(&b, 2, 0, &tx_stop);
            drop_sender(&b, 2, 0, tx_stop);
        });

        let mut w = SlotWaiter::new();
        let got = poll_one_blocking(&h, 0, 0, &mut w, &tx);
        h_give.join().unwrap();
        h_stop.join().unwrap();
        if let Some(s) = got {
            give(&h, 0, 0, &tx, s);
        }
        let _: (Vec<Recv<u32>>, Vec<u32>) = close(&h, 0, 0, &mut rx, &0);
        h.assert_consistent();
    });
}

#[test]
fn slots_call_future_drop_detach_races_answer_and_close() {
    let _: usize = model(2, || {
        let h: H<u32, u32> = History::new(Slots::new(1, 1, 1));
        let cfg = Config::new(1, 1, 2, Token::new(1));
        let (tx, mut rx) = mailbox_parked::<u32, u32>(cfg);
        let tx2 = clone_sender(&h, 0, 0, &tx);
        let a = h.clone();
        let t = loom::thread::spawn(move || {
            // Answered or not, the call is abandoned here: the future ends with
            // this thread, which is what the slot must survive.
            poll_once_then_drop(&a, 1, 0, &tx2, |s| s, 999);
            drop_sender(&a, 1, 0, tx2);
        });
        match recv(&h, 0, 0, &mut rx) {
            Recv::Message(s) => {
                let _: Option<u32> = answer(&h, 0, 0, &mut rx, s, 42);
            }
            Recv::Closed | Recv::Stop => {}
        }
        let _: (Vec<Recv<u32>>, Vec<u32>) = close(&h, 0, 0, &mut rx, &999);
        t.join().unwrap();
        h.assert_consistent();
    });
}
