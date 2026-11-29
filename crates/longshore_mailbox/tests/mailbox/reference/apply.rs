// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What each call does to the reference, and returns. Each follows the
//! real code's path: `try_send` and `stop` on the queue, `poll_one` on the
//! pool, `send_slot`, `poll_answer`, `detach` and `answer` on the cells, a
//! `call` future's stages, and `try_recv`, `close` and `close_unanswered`.

use super::*;

impl Reference {
    /// Run `op`, as the real mailbox would, and return what it returns.
    pub fn apply(&mut self, op: Op) -> Ret {
        let ret = self.run(op);
        self.note(&ret);
        ret
    }

    /// The cases `ret` reaches.
    fn note(&mut self, ret: &Ret) {
        let case = match ret {
            Ret::Sent(Err(Refused::Full)) => 1 << 0,
            Ret::Ready(CLOSED) => 1 << 2,
            Ret::Ready(_) | Ret::Detached(Some(_)) => 1 << 1,
            Ret::Tag(Some(_)) => 1 << 3,
            Ret::Tags(tags) if !tags.is_empty() => 1 << 3,
            Ret::Recv(Got::Stop) => 1 << 4,
            Ret::Items(items) if items.contains(&Got::Stop) => 1 << 4,
            Ret::Unit
            | Ret::Pending
            | Ret::Slot(_)
            | Ret::Sent(_)
            | Ret::Detached(None)
            | Ret::Recv(_)
            | Ret::Tag(None)
            | Ret::Items(_)
            | Ret::Tags(_) => 0,
        };
        self.last = case;
    }

    fn run(&mut self, op: Op) -> Ret {
        match op {
            Op::Call(c) => {
                self.calls[c] = Stage::Slot;
                self.poll_call(c)
            }
            Op::Poll(c) => self.poll_call(c),
            Op::Drop(c) => {
                match self.calls[c] {
                    Stage::Queued(slot, _) => self.free.push(slot),
                    Stage::Sent(slot) => {
                        let _: Option<u32> = self.detach(slot);
                    }
                    Stage::Fresh | Stage::Slot | Stage::Done => {}
                }
                self.calls[c] = Stage::Done;
                Ret::Unit
            }
            Op::TrySend(c) => {
                self.plain_sent[c] = true;
                Ret::Sent(self.try_send(plain_msg(c)))
            }
            Op::Stop => {
                self.stop_used = true;
                self.is_closed = true;
                if !(self.queue_closed || self.stopped) {
                    self.stopped = true;
                    self.items.push_back(Item::Stop);
                }
                Ret::Unit
            }
            Op::RawTake | Op::RawSend | Op::RawGive | Op::RawPoll | Op::RawDetach => self.raw(op),
            Op::TryRecv => Ret::Recv(self.try_recv()),
            Op::Answer(msg) => {
                self.received &= !bit(msg);
                Ret::Tag(self.answer(msg))
            }
            Op::BeginClose => Ret::Items(self.begin_close()),
            Op::FinishClose => Ret::Tags(self.finish_close()),
        }
    }

    /// The raw caller's calls.
    fn raw(&mut self, op: Op) -> Ret {
        match op {
            Op::RawTake => match self.poll_one() {
                None => {
                    self.raw = Raw::Waiting;
                    Ret::Pending
                }
                Some(None) => {
                    self.raw = Raw::Done;
                    Ret::Slot(None)
                }
                Some(Some(slot)) => {
                    self.raw = Raw::Held(slot);
                    Ret::Slot(Some(slot))
                }
            },
            Op::RawSend => {
                let Raw::Held(slot) = self.raw else {
                    unreachable!("not enabled")
                };
                let sent = self.send_slot(slot, Some(TAG), raw_msg(slot));
                if sent.is_ok() {
                    self.raw = Raw::Sent(slot);
                }
                Ret::Sent(sent)
            }
            Op::RawGive => {
                let Raw::Held(slot) = self.raw else {
                    unreachable!("not enabled")
                };
                self.free.push(slot);
                self.raw = Raw::Done;
                Ret::Unit
            }
            Op::RawPoll => {
                let Raw::Sent(slot) = self.raw else {
                    unreachable!("not enabled")
                };
                match self.poll_answer(slot) {
                    Some(a) => {
                        self.raw = Raw::Done;
                        Ret::Ready(a)
                    }
                    None => Ret::Pending,
                }
            }
            Op::RawDetach => {
                let Raw::Sent(slot) = self.raw else {
                    unreachable!("not enabled")
                };
                self.raw = Raw::Done;
                Ret::Detached(self.detach(slot))
            }
            Op::Call(_)
            | Op::Poll(_)
            | Op::Drop(_)
            | Op::TrySend(_)
            | Op::Stop
            | Op::TryRecv
            | Op::Answer(_)
            | Op::BeginClose
            | Op::FinishClose => unreachable!("not the raw caller's"),
        }
    }

    fn try_send(&mut self, msg: u32) -> Result<(), Refused> {
        let sent = if self.queue_closed || self.stopped {
            Err(Refused::Closed)
        } else if self.count >= CAPACITY {
            Err(Refused::Full)
        } else {
            self.items.push_back(Item::Msg(msg));
            self.count += 1;
            Ok(())
        };
        // A message refused for a full queue may be sent again, and then
        // counts as accepted, not refused.
        match sent {
            Ok(()) => {
                self.accepted |= bit(msg);
                self.refused &= !bit(msg);
            }
            Err(_) => self.refused |= bit(msg),
        }
        sent
    }

    /// `SlotWaiter::poll_one`: `None` while waiting, `Some(None)` closed.
    fn poll_one(&mut self) -> Option<Option<u32>> {
        if self.is_closed {
            return Some(None);
        }
        self.free.pop().map(Some)
    }

    fn send_slot(&mut self, slot: u32, tag: Option<u32>, msg: u32) -> Result<(), Refused> {
        self.cells[slot as usize] = Cell {
            sent: true,
            answer: None,
            tag,
            detached: false,
        };
        let sent = self.try_send(msg);
        if sent.is_err() {
            self.cells[slot as usize] = Cell::default();
        }
        sent
    }

    fn poll_answer(&mut self, slot: u32) -> Option<u32> {
        let answer = self.cells[slot as usize].answer.take()?;
        self.cells[slot as usize] = Cell::default();
        self.free.push(slot);
        Some(answer)
    }

    fn detach(&mut self, slot: u32) -> Option<u32> {
        if let Some(a) = self.poll_answer(slot) {
            return Some(a);
        }
        self.cells[slot as usize].detached = true;
        None
    }

    /// A `call` future polled: its slot, its send, then its answer.
    fn poll_call(&mut self, c: usize) -> Ret {
        if self.calls[c] == Stage::Slot {
            match self.poll_one() {
                None => return Ret::Pending,
                Some(None) => {
                    self.calls[c] = Stage::Done;
                    return Ret::Ready(CLOSED);
                }
                Some(Some(slot)) => self.calls[c] = Stage::Queued(slot, call_msg(c, slot)),
            }
        }
        if let Stage::Queued(slot, msg) = self.calls[c] {
            match self.send_slot(slot, None, msg) {
                Ok(()) => self.calls[c] = Stage::Sent(slot),
                Err(Refused::Closed) => {
                    self.free.push(slot);
                    self.calls[c] = Stage::Done;
                    return Ret::Ready(CLOSED);
                }
                Err(Refused::Full) => return Ret::Pending,
            }
        }
        let Stage::Sent(slot) = self.calls[c] else {
            unreachable!("a polled call is waiting, queued or sent")
        };
        match self.poll_answer(slot) {
            Some(a) => {
                self.calls[c] = Stage::Done;
                Ret::Ready(a)
            }
            None => Ret::Pending,
        }
    }

    fn take(&mut self, msg: u32) {
        if self.stops > 0 {
            self.after_stop = true;
        }
        if self.taken & bit(msg) != 0 {
            self.taken_twice = true;
        }
        self.taken |= bit(msg);
    }

    fn try_recv(&mut self) -> Got {
        if self.receiver_closed || self.stop_seen {
            return Got::Closed;
        }
        while let Some(item) = self.items.pop_front() {
            match item {
                Item::Msg(m) => {
                    self.count -= 1;
                    self.take(m);
                    if slot_of(m).is_some() {
                        self.received |= bit(m);
                    }
                    return Got::Message(m);
                }
                Item::Stop => self.stop_pending = true,
            }
        }
        if self.stop_pending && self.count == 0 {
            self.stop_pending = false;
            self.stop_seen = true;
            self.stops += 1;
            return Got::Stop;
        }
        Got::Empty
    }

    /// Tag `slot`'s detached caller left, returned after freeing the slot.
    fn give_tag(&mut self, slot: u32) -> Option<u32> {
        let tag = self.cells[slot as usize].tag.take();
        self.cells[slot as usize] = Cell::default();
        // A deliberate bug the reference model must find: the tag is
        // returned before its slot is free.
        #[cfg(longshore_mutant = "mailbox_answer_before_free")]
        if tag.is_some() {
            self.tag_early = true;
        }
        self.free.push(slot);
        if tag.is_some() {
            if !self.free.contains(&slot) {
                self.tag_early = true;
            }
            self.tags += 1;
        }
        tag
    }

    fn answer(&mut self, msg: u32) -> Option<u32> {
        let slot = slot_of(msg).expect("an answered message has a slot");
        if self.cells[slot as usize].detached {
            return self.give_tag(slot);
        }
        let cell = &mut self.cells[slot as usize];
        cell.sent = false;
        cell.answer = Some(answer_of(msg));
        None
    }

    fn begin_close(&mut self) -> Vec<Got> {
        let mut out = Vec::new();
        self.is_closed = true;
        self.queue_closed = true;
        while let Some(item) = self.items.pop_front() {
            match item {
                Item::Msg(m) => {
                    self.count -= 1;
                    self.take(m);
                    out.push(Got::Message(m));
                }
                Item::Stop => self.stop_pending = true,
            }
        }
        if self.stop_pending {
            self.stop_pending = false;
            self.stop_seen = true;
            self.stops += 1;
            out.push(Got::Stop);
        }
        self.receiver_closed = true;
        out
    }

    fn finish_close(&mut self) -> Vec<u32> {
        let mut tags = Vec::new();
        for slot in 0..SLOTS {
            let current = self.cells[slot as usize];
            if !current.sent || current.answer.is_some() {
                continue;
            }
            if current.detached {
                tags.extend(self.give_tag(slot));
                continue;
            }
            let cell = &mut self.cells[slot as usize];
            cell.sent = false;
            cell.answer = Some(CLOSED);
        }
        self.received = 0;
        self.finished = true;
        tags
    }
}
