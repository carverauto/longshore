// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `loom` model tests for the bounded lock-free queue, in-band `stop`,
//! atomic `close` vs `send`, `wait_stop` race, waiter slots, detach ordering,
//! and closing unanswered cells.
//!
//! Each queue test records every call it makes and what it got, and fails
//! unless some order of those calls, each run alone on the sequential spec
//! (`seq.rs`) at a point between its start and its end, gives every result
//! observed: besides its own assertions, every interleaving's whole history
//! must be one the queue could give one call at a time.

#![cfg(longshore_model)]

use longshore_mailbox::{queue_parked, QueueReceiver, QueueSender, Recv, TryRecv, TrySendError};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

#[cfg(test)]
#[path = "../../../longshore_common/tests/explore/history.rs"]
mod history;
#[cfg(test)]
#[path = "seq.rs"]
mod seq;
#[cfg(test)]
#[path = "seq_slots.rs"]
mod seq_slots;
#[path = "model/slots.rs"]
mod slots;

use history::History;
use seq::{QOp, QRet, Queue};

/// Run `f` in every interleaving `loom` reaches within `bound`
/// preemptions; how many it ran.
fn model(bound: usize, f: impl Fn() + Send + Sync + 'static) -> usize {
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = runs.clone();
    let mut b = loom::model::Builder::new();
    b.preemption_bound = Some(bound);
    b.check(move || {
        let _: usize = counted.fetch_add(1, Ordering::Relaxed);
        f();
    });
    runs.load(Ordering::Relaxed)
}

type H = Arc<History<Queue>>;

fn send(h: &H, t: usize, tx: &QueueSender<u32>, v: u32) -> Result<(), TrySendError<u32>> {
    h.record(t, QOp::TrySend(v), || {
        let r = tx.try_send(v);
        (r, QRet::sent(r))
    })
}

fn stop(h: &H, t: usize, tx: &QueueSender<u32>) {
    h.record(t, QOp::Stop, || (tx.stop(), QRet::Unit));
}

fn wake(h: &H, t: usize, tx: &QueueSender<u32>) {
    h.record(t, QOp::Wake, || (tx.wake(), QRet::Unit));
}

fn clone_sender(h: &H, t: usize, tx: &QueueSender<u32>) -> QueueSender<u32> {
    h.record(t, QOp::CloneSender, || (tx.clone(), QRet::Unit))
}

fn drop_sender(h: &H, t: usize, tx: QueueSender<u32>) {
    h.record(t, QOp::DropSender, || (drop(tx), QRet::Unit));
}

fn recv(h: &H, t: usize, rx: &mut QueueReceiver<u32>) -> Recv<u32> {
    h.record(t, QOp::RecvParked, || {
        let r = rx.recv_parked();
        (r, QRet::recv(r))
    })
}

fn try_recv(h: &H, t: usize, rx: &mut QueueReceiver<u32>) -> TryRecv<u32> {
    h.record(t, QOp::TryRecv, || {
        let r = rx.try_recv();
        (r, QRet::try_recv(r))
    })
}

fn close(h: &H, t: usize, rx: &mut QueueReceiver<u32>) -> Vec<Recv<u32>> {
    h.record(t, QOp::Close, || {
        let mut items = Vec::new();
        rx.close(|item| items.push(item));
        (items.clone(), QRet::Items(items))
    })
}

fn wait_stop(h: &H, t: usize, rx: &mut QueueReceiver<u32>) {
    h.record(t, QOp::WaitStop, || (rx.wait_stop(), QRet::Unit));
}

#[test]
fn queue_two_senders_and_receiver() {
    let _: usize = model(2, || {
        let h = History::new(Queue::new(2));
        let (tx1, mut rx) = queue_parked::<u32>(2);
        let tx2 = clone_sender(&h, 0, &tx1);
        let (a, b) = (h.clone(), h.clone());
        let h1 = loom::thread::spawn(move || {
            send(&a, 1, &tx1, 10).unwrap();
            drop_sender(&a, 1, tx1);
        });
        let h2 = loom::thread::spawn(move || {
            send(&b, 2, &tx2, 20).unwrap();
            drop_sender(&b, 2, tx2);
        });
        let mut got = Vec::new();
        while got.len() < 2 {
            match recv(&h, 0, &mut rx) {
                Recv::Message(v) => got.push(v),
                other @ (Recv::Stop | Recv::Closed) => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(recv(&h, 0, &mut rx), Recv::Closed);
        got.sort_unstable();
        assert_eq!(got, vec![10, 20]);
        h1.join().unwrap();
        h2.join().unwrap();
        h.assert_consistent();
    });
}

#[test]
fn queue_full_and_wraparound() {
    let _: usize = model(2, || {
        let h = History::new(Queue::new(1));
        let (tx, mut rx) = queue_parked::<u32>(1);
        send(&h, 0, &tx, 1).unwrap();
        assert_eq!(send(&h, 0, &tx, 99), Err(TrySendError::Full(99)));
        assert_eq!(recv(&h, 0, &mut rx), Recv::Message(1));

        let a = h.clone();
        let t = loom::thread::spawn(move || {
            send(&a, 1, &tx, 2).unwrap();
            // After cap=1 is drained, wraps around to slot 0/1.
            assert!(matches!(
                send(&a, 1, &tx, 3),
                Ok(()) | Err(TrySendError::Full(3))
            ));
            drop_sender(&a, 1, tx);
        });
        assert_eq!(recv(&h, 0, &mut rx), Recv::Message(2));
        match recv(&h, 0, &mut rx) {
            Recv::Message(3) => assert_eq!(recv(&h, 0, &mut rx), Recv::Closed),
            Recv::Closed => {}
            other @ (Recv::Message(_) | Recv::Stop) => panic!("unexpected {other:?}"),
        }
        t.join().unwrap();
        h.assert_consistent();
    });
}

#[test]
fn queue_stop_when_full_and_refuses_after() {
    let _: usize = model(2, || {
        let h = History::new(Queue::new(1));
        let (tx, mut rx) = queue_parked::<u32>(1);
        send(&h, 0, &tx, 7).unwrap();
        assert_eq!(send(&h, 0, &tx, 8), Err(TrySendError::Full(8)));
        let a = h.clone();
        let t = loom::thread::spawn(move || {
            stop(&a, 1, &tx);
            assert_eq!(send(&a, 1, &tx, 9), Err(TrySendError::Closed(9)));
            drop_sender(&a, 1, tx);
        });
        assert_eq!(recv(&h, 0, &mut rx), Recv::Message(7));
        assert_eq!(recv(&h, 0, &mut rx), Recv::Stop);
        assert_eq!(recv(&h, 0, &mut rx), Recv::Closed);
        t.join().unwrap();
        h.assert_consistent();
    });
}

/// Two sends racing the receiver's close; recorded or not, to compare the
/// interleavings `loom` runs.
#[cfg(test)]
fn send_racing_close(recorded: bool) {
    let h = History::new(Queue::new(2));
    let (tx1, mut rx) = queue_parked::<u32>(2);
    let tx2 = if recorded {
        clone_sender(&h, 0, &tx1)
    } else {
        tx1.clone()
    };
    let sender = move |t: usize, tx: QueueSender<u32>, v: u32, history: H| {
        loom::thread::spawn(move || {
            let r = if recorded {
                send(&history, t, &tx, v)
            } else {
                tx.try_send(v)
            };
            if recorded {
                drop_sender(&history, t, tx);
            }
            r
        })
    };
    let h1 = sender(1, tx1, 1, h.clone());
    let h2 = sender(2, tx2, 2, h.clone());

    let mut taken = Vec::new();
    loop {
        let got = if recorded {
            try_recv(&h, 0, &mut rx)
        } else {
            rx.try_recv()
        };
        let TryRecv::Message(v) = got else { break };
        taken.push(v);
    }
    let items = if recorded {
        close(&h, 0, &mut rx)
    } else {
        let mut items = Vec::new();
        rx.close(|item| items.push(item));
        items
    };
    taken.extend(items.iter().filter_map(|item| match *item {
        Recv::Message(v) => Some(v),
        Recv::Stop | Recv::Closed => None,
    }));

    let r1 = h1.join().unwrap();
    let r2 = h2.join().unwrap();
    for (val, res) in [(1, r1), (2, r2)] {
        match res {
            Ok(()) => assert!(taken.contains(&val), "accepted msg {val} lost"),
            Err(TrySendError::Closed(v)) => {
                assert_eq!(v, val);
                assert!(!taken.contains(&val), "refused msg {val} also taken");
            }
            Err(TrySendError::Full(_)) => panic!("cap 2 cannot be full"),
        }
    }
    if recorded {
        h.assert_consistent();
    }
}

#[test]
fn queue_send_racing_close() {
    let _: usize = model(2, || send_racing_close(true));
}

#[test]
fn recording_a_history_adds_no_interleavings() {
    let plain = model(2, || send_racing_close(false));
    let recorded = model(2, || send_racing_close(true));
    assert_eq!(plain, recorded, "interleavings without and with recording");
    assert!(plain > 1, "{plain} interleavings");
}

#[test]
fn queue_close_and_wait_stop_racing_stop() {
    let _: usize = model(2, || {
        let h = History::new(Queue::new(1));
        let (tx, mut rx) = queue_parked::<u32>(1);
        let a = h.clone();
        let t = loom::thread::spawn(move || {
            stop(&a, 1, &tx);
            drop_sender(&a, 1, tx);
        });
        let _: Vec<Recv<u32>> = close(&h, 0, &mut rx);
        wait_stop(&h, 0, &mut rx);
        t.join().unwrap();
        h.assert_consistent();
    });
}

#[test]
fn queue_try_send_racing_stop_try_recv() {
    let _: usize = model(2, || {
        let h = History::new(Queue::new(2));
        let (tx1, mut rx) = queue_parked::<u32>(2);
        let tx2 = clone_sender(&h, 0, &tx1);
        let (a, b) = (h.clone(), h.clone());
        let h1 = loom::thread::spawn(move || {
            let r = send(&a, 1, &tx1, 42);
            drop_sender(&a, 1, tx1);
            r
        });
        let h2 = loom::thread::spawn(move || {
            stop(&b, 2, &tx2);
            drop_sender(&b, 2, tx2);
        });

        let mut before_stop = Vec::new();
        let mut after_stop = Vec::new();
        let mut stopped = false;
        loop {
            match try_recv(&h, 0, &mut rx) {
                TryRecv::Message(v) => {
                    if stopped {
                        after_stop.push(v);
                    } else {
                        before_stop.push(v);
                    }
                }
                TryRecv::Stop => {
                    assert!(!stopped, "duplicate Stop");
                    stopped = true;
                }
                TryRecv::Empty => loom::thread::yield_now(),
                TryRecv::Closed => break,
            }
        }
        let r1 = h1.join().unwrap();
        h2.join().unwrap();
        assert!(stopped, "Stop must be observed");
        assert!(after_stop.is_empty(), "messages after Stop: {after_stop:?}");
        match r1 {
            Ok(()) => assert_eq!(before_stop, vec![42]),
            Err(TrySendError::Closed(42)) => assert!(before_stop.is_empty()),
            other => panic!("unexpected try_send result: {other:?}"),
        }
        h.assert_consistent();
    });
}

/// The messages among `items`.
fn messages(items: &[Recv<u32>]) -> Vec<u32> {
    items
        .iter()
        .filter_map(|i| match *i {
            Recv::Message(v) => Some(v),
            Recv::Stop | Recv::Closed => None,
        })
        .collect()
}

#[test]
fn queue_try_send_racing_stop_close() {
    let _: usize = model(2, || {
        let h = History::new(Queue::new(1));
        let (tx1, mut rx) = queue_parked::<u32>(1);
        let tx2 = clone_sender(&h, 0, &tx1);
        let (a, b) = (h.clone(), h.clone());
        let h1 = loom::thread::spawn(move || {
            let r = send(&a, 1, &tx1, 42);
            drop_sender(&a, 1, tx1);
            r
        });
        let h2 = loom::thread::spawn(move || {
            stop(&b, 2, &tx2);
            drop_sender(&b, 2, tx2);
        });

        let items = close(&h, 0, &mut rx);

        let r1 = h1.join().unwrap();
        h2.join().unwrap();
        if let Some(pos) = items.iter().position(|i| matches!(i, Recv::Stop)) {
            assert_eq!(pos + 1, items.len(), "items after Stop: {items:?}");
        }
        let msgs = messages(&items);
        match r1 {
            Ok(()) => assert_eq!(msgs, vec![42]),
            Err(TrySendError::Closed(42)) => assert!(msgs.is_empty()),
            other => panic!("unexpected try_send result: {other:?}"),
        }
        h.assert_consistent();
    });
}

#[test]
fn queue_try_send_racing_stop_try_recv_then_close() {
    let _: usize = model(2, || {
        let h = History::new(Queue::new(2));
        let (tx1, mut rx) = queue_parked::<u32>(2);
        let tx2 = clone_sender(&h, 0, &tx1);
        let (a, b) = (h.clone(), h.clone());
        let h1 = loom::thread::spawn(move || {
            let r = send(&a, 1, &tx1, 42);
            drop_sender(&a, 1, tx1);
            r
        });
        let h2 = loom::thread::spawn(move || {
            stop(&b, 2, &tx2);
            drop_sender(&b, 2, tx2);
        });

        let mut items = Vec::new();
        match try_recv(&h, 0, &mut rx) {
            TryRecv::Message(v) => items.push(Recv::Message(v)),
            TryRecv::Stop => items.push(Recv::Stop),
            TryRecv::Empty | TryRecv::Closed => {}
        }
        items.extend(close(&h, 0, &mut rx));

        let r1 = h1.join().unwrap();
        h2.join().unwrap();
        let stop_count = items.iter().filter(|i| matches!(i, Recv::Stop)).count();
        assert!(stop_count <= 1, "duplicate Stop: {items:?}");
        if let Some(pos) = items.iter().position(|i| matches!(i, Recv::Stop)) {
            assert_eq!(pos + 1, items.len(), "items after Stop: {items:?}");
        }
        let msgs = messages(&items);
        match r1 {
            Ok(()) => assert_eq!(msgs, vec![42]),
            Err(TrySendError::Closed(42)) => assert!(msgs.is_empty()),
            other => panic!("unexpected try_send result: {other:?}"),
        }
        h.assert_consistent();
    });
}

#[test]
fn queue_concurrent_stops_emit_at_most_one_stop() {
    let _: usize = model(2, || {
        let h = History::new(Queue::new(2));
        let (tx1, mut rx) = queue_parked::<u32>(2);
        let tx2 = clone_sender(&h, 0, &tx1);
        assert!(send(&h, 0, &tx1, 7).is_ok(), "the queue holds two");
        let (a, b) = (h.clone(), h.clone());
        let h1 = loom::thread::spawn(move || {
            stop(&a, 1, &tx1);
            drop_sender(&a, 1, tx1);
        });
        let h2 = loom::thread::spawn(move || {
            stop(&b, 2, &tx2);
            drop_sender(&b, 2, tx2);
        });
        let mut stops = 0;
        let mut msgs = Vec::new();
        loop {
            match recv(&h, 0, &mut rx) {
                Recv::Message(m) => msgs.push(m),
                Recv::Stop => stops += 1,
                Recv::Closed => break,
            }
        }
        h1.join().unwrap();
        h2.join().unwrap();
        assert_eq!(stops, 1);
        assert_eq!(msgs, vec![7]);
        h.assert_consistent();
    });
}

#[test]
fn queue_recv_parked_races_wake_try_send_and_last_sender_drop() {
    let _: usize = model(2, || {
        let h = History::new(Queue::new(2));
        let (tx, mut rx) = queue_parked::<u32>(2);
        let a = h.clone();
        let t = loom::thread::spawn(move || {
            wake(&a, 1, &tx);
            assert!(send(&a, 1, &tx, 9).is_ok(), "the queue holds two");
            drop_sender(&a, 1, tx);
        });
        let mut msgs = Vec::new();
        while let Recv::Message(v) = recv(&h, 0, &mut rx) {
            msgs.push(v);
        }
        t.join().unwrap();
        assert_eq!(msgs, vec![9]);
        h.assert_consistent();
    });
}
