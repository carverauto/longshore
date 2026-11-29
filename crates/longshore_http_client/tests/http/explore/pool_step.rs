// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The driver's step, and the invariants and cases at a quiet point.

use super::{finished, fired, outcome, World, BODY_A, BODY_LEN, HEARTBEAT, MS, REQUESTS, RX};
use crate::explore::{Seen, Stepped};
use longshore_common::io::{Io, Op, Token};
use longshore_http_client::client::{Error, Handled, Phase};

const RESET: u16 = 1 << 0;
const SHORT_SEND: u16 = 1 << 1;
const PARTIAL_RECV: u16 = 1 << 2;

/// One step: start what the pool takes, run one tick, and hand out every
/// completion it brought.
pub fn step(w: &mut World) -> Stepped {
    let before: Vec<(Phase, u64)> = w.client.phases().collect();
    while w.started < REQUESTS {
        match w
            .client
            .start(&mut w.io, w.started as u64, &super::request(w.started))
        {
            Ok(()) => w.started += 1,
            Err(Error::Busy) => break,
            Err(e) => {
                w.ended[w.started] = Some(Err(format!("refused at start: {e:?}")));
                w.started += 1;
            }
        }
    }
    w.cases = 0;
    let mut errors: Vec<(u64, bool)> = Vec::new();
    w.io.tick(true, &mut w.out).expect("the simulation goes on");
    while let Some(c) = w.out.pop() {
        if c.token().get() == HEARTBEAT {
            w.client.tick(&mut w.io);
            w.io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                .expect("heartbeat");
            continue;
        }
        let handled = w.client.on_completion(&mut w.io, c);
        if matches!(handled, Handled::NotMine) && !w.server.on_completion(&mut w.io, c) {
            w.broken |= 1 << 5;
        }
        let Some(done) = finished(handled) else {
            continue;
        };
        let t = done.token() as usize;
        if t >= REQUESTS || w.ended[t].is_some() {
            w.broken |= 1 << 0;
            continue;
        }
        let result = outcome(&done);
        if let Ok((status, len)) = result {
            if !stored_well(w, t, status, len) {
                w.broken |= 1 << 1;
            }
            if let Ok(r) = done.result() {
                if w.replaced[r.conn() as usize] {
                    w.cases |= 1 << 7;
                }
            }
        }
        errors.push((done.token(), result.is_err()));
        w.ended[t] = Some(result);
    }
    let (faults, asked) = fired(&w.io, w.asked_seen);
    w.asked_seen = asked;
    note_failures(w, &before, &errors);
    note_cases(w, &before, &errors, faults);
    if w.settled() {
        Stepped::Ended
    } else {
        Stepped::Going
    }
}

/// A response that ended well is what the server stores: 200 and no body
/// for each PUT; for the GET, 404 or 200 with `/a`'s bytes exactly.
fn stored_well(w: &mut World, t: usize, status: u16, len: u32) -> bool {
    match t {
        0 | 1 => status == 200,
        _ => match status {
            404 => true,
            200 => {
                let n = BODY_LEN as usize;
                let want: Vec<u8> = w.io.buf(BODY_A)[..n].to_vec();
                len == BODY_LEN && w.io.buf(RX)[..n] == want[..]
            }
            _ => false,
        },
    }
}

/// A request that failed marks the connection it was on.
fn note_failures(w: &mut World, before: &[(Phase, u64)], ended: &[(u64, bool)]) {
    for &(token, failed) in ended {
        if !failed {
            continue;
        }
        if let Some(i) = before
            .iter()
            .position(|&(p, t)| t == token && p != Phase::Idle)
        {
            w.failed[i] = true;
            w.replaced[i] = true;
        }
    }
    for (i, (phase, _)) in w.client.phases().enumerate() {
        if matches!(phase, Phase::Closed | Phase::Closing | Phase::Connecting) {
            w.failed[i] = false;
        }
    }
}

fn note_cases(w: &mut World, before: &[(Phase, u64)], ended: &[(u64, bool)], faults: u16) {
    let was = |phases: &[Phase]| before.iter().any(|(p, _)| phases.contains(p));
    let failed_in = |phases: &[Phase]| {
        ended.iter().any(|&(token, failed)| {
            failed
                && before
                    .iter()
                    .any(|&(p, t)| t == token && phases.contains(&p))
        })
    };
    if faults & RESET != 0 {
        if failed_in(&[Phase::SendHead, Phase::SendBody]) {
            w.cases |= 1 << 0;
        }
        if failed_in(&[Phase::RecvHead]) {
            w.cases |= 1 << 1;
        }
        if failed_in(&[Phase::RecvBody]) {
            w.cases |= 1 << 2;
        }
    }
    if faults & SHORT_SEND != 0 {
        if was(&[Phase::SendHead]) {
            w.cases |= 1 << 3;
        }
        if was(&[Phase::SendBody]) {
            w.cases |= 1 << 4;
        }
    }
    if faults & PARTIAL_RECV != 0 {
        if was(&[Phase::RecvHead]) {
            w.cases |= 1 << 5;
        }
        if was(&[Phase::RecvBody]) {
            w.cases |= 1 << 6;
        }
    }
}

/// The invariants and cases at a quiet point.
pub fn seen(w: &World, cases: &[usize]) -> Seen {
    let mut seen = Seen::new().settled(w.settled());
    for i in 0..6 {
        if w.broken & (1 << i) != 0 {
            seen = seen.broken(i);
        }
    }
    // No connection carries two requests: the tokens of connections busy
    // with a request differ.
    let busy: Vec<u64> = w
        .client
        .phases()
        .filter(|(p, _)| !matches!(p, Phase::Idle | Phase::Closed | Phase::Closing))
        .map(|(_, t)| t)
        .collect();
    if (1..busy.len()).any(|k| busy[..k].contains(&busy[k])) {
        seen = seen.broken(2);
    }
    // A connection whose request failed is closed before it is used again.
    for (i, (phase, _)) in w.client.phases().enumerate() {
        if w.failed[i] && phase == Phase::Idle {
            seen = seen.broken(3);
        }
    }
    if w.client.in_flight() != w.started - w.ended() {
        seen = seen.broken(4);
    }
    for (local, &case) in cases.iter().enumerate() {
        if w.cases & (1 << case) != 0 {
            seen = seen.reached(local);
        }
    }
    seen
}
