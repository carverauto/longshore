// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What each call does, following the real code's path: the queue, the
//! pool, the cells, and the stages of a `call`.

use super::*;

impl<M: Copy, A: Clone> Mailbox<M, A> {
    fn try_send(&mut self, msg: M) -> Result<(), bool> {
        if self.closed || self.stopped {
            return Err(false);
        }
        if self.count >= self.cap {
            return Err(true);
        }
        self.items.push_back(Entry::Msg(msg));
        self.count += 1;
        Ok(())
    }

    fn send_slot(&mut self, slot: u32, tag: Option<u32>, msg: M) -> Result<(), bool> {
        self.cells[slot as usize] = Cell {
            sent: true,
            answer: None,
            tag,
            detached: false,
        };
        let sent = self.try_send(msg);
        if sent.is_err() {
            self.cells[slot as usize] = Cell::idle();
        }
        sent
    }

    fn is_closed(&self) -> bool {
        self.closed || self.stopped
    }

    fn try_recv(&mut self) -> Option<Recv<M>> {
        if self.receiver_closed || self.stop_seen {
            return Some(Recv::Closed);
        }
        while let Some(e) = self.items.pop_front() {
            match e {
                Entry::Msg(m) => {
                    self.count -= 1;
                    return Some(Recv::Message(m));
                }
                Entry::Stop => self.stop_pending = true,
            }
        }
        if (self.stop_pending || self.senders == 0) && self.count == 0 {
            if self.stop_pending {
                self.stop_pending = false;
                self.stop_seen = true;
                return Some(Recv::Stop);
            }
            if !self.stopped {
                return Some(Recv::Closed);
            }
        }
        None
    }

    fn take_answer(&mut self, slot: u32) -> Option<A> {
        let answer = self.cells[slot as usize].answer.take()?;
        self.cells[slot as usize] = Cell::idle();
        self.free.push(slot);
        Some(answer)
    }

    fn answer(&mut self, slot: u32, value: A) -> Option<u32> {
        let cell = &mut self.cells[slot as usize];
        if cell.detached {
            let tag = cell.tag.take();
            *cell = Cell::idle();
            self.free.push(slot);
            return tag;
        }
        cell.sent = false;
        cell.answer = Some(value);
        None
    }

    fn detach(&mut self, slot: u32) -> Option<A> {
        if let Some(a) = self.take_answer(slot) {
            return Some(a);
        }
        self.cells[slot as usize].detached = true;
        None
    }

    fn close(&mut self, closed: &A) -> (Vec<Recv<M>>, Vec<u32>) {
        let mut items = Vec::new();
        if !self.receiver_closed {
            self.closed = true;
            while let Some(e) = self.items.pop_front() {
                match e {
                    Entry::Msg(m) => {
                        self.count -= 1;
                        items.push(Recv::Message(m));
                    }
                    Entry::Stop => self.stop_pending = true,
                }
            }
            if self.stop_pending {
                self.stop_pending = false;
                self.stop_seen = true;
                items.push(Recv::Stop);
            }
            self.receiver_closed = true;
        }
        let mut tags = Vec::new();
        for slot in 0..self.cells.len() {
            let cell = &mut self.cells[slot];
            if !cell.sent || cell.answer.is_some() {
                continue;
            }
            if cell.detached {
                let tag = cell.tag.take();
                *cell = Cell::idle();
                self.free.push(slot as u32);
                tags.extend(tag);
                continue;
            }
            cell.sent = false;
            cell.answer = Some(closed.clone());
        }
        (items, tags)
    }
}

impl<M: Copy, A: Clone> Slots<M, A> {
    pub(super) fn run(&mut self, op: &SOp<M, A>) -> SRet<M, A> {
        match op {
            SOp::CloneSender(b) => {
                self.boxes[*b].senders += 1;
                SRet::Unit
            }
            SOp::DropSender(b) => {
                self.boxes[*b].senders -= 1;
                SRet::Unit
            }
            SOp::Stop(b) => {
                let m = &mut self.boxes[*b];
                if !(m.closed || m.stopped) {
                    m.stopped = true;
                    m.items.push_back(Entry::Stop);
                }
                SRet::Unit
            }
            SOp::RecvParked(b) => match self.boxes[*b].try_recv() {
                Some(r) => SRet::Got(r),
                None => SRet::WouldBlock,
            },
            SOp::Answer(b, slot, value) => SRet::Tag(self.boxes[*b].answer(*slot, value.clone())),
            SOp::PollOne { b, blocking, open } => {
                let m = &mut self.boxes[*b];
                if *open && m.is_closed() {
                    return SRet::Slot(None);
                }
                match m.free.pop() {
                    Some(slot) => SRet::Slot(Some(slot)),
                    None if *blocking => SRet::WouldBlock,
                    None => SRet::Pending,
                }
            }
            SOp::PollTake(b) => match self.boxes[*b].free.pop() {
                Some(slot) => SRet::Taken(slot),
                None => SRet::Pending,
            },
            SOp::PollMany {
                boxes,
                first,
                take_closed,
            } => self.poll_many(boxes, *first, *take_closed),
            SOp::Give(b, slot) => {
                self.boxes[*b].free.push(*slot);
                SRet::Unit
            }
            SOp::SendSlot { b, slot, tag, msg } => {
                SRet::Sent(self.boxes[*b].send_slot(*slot, *tag, *msg))
            }
            SOp::Detach(b, slot) => SRet::Detached(self.boxes[*b].detach(*slot)),
            SOp::PollAnswer { b, slot, blocking } => match self.boxes[*b].take_answer(*slot) {
                Some(a) => SRet::Answer(a),
                None if *blocking => SRet::WouldBlock,
                None => SRet::Pending,
            },
            SOp::Close(b, closed) => {
                let (items, tags) = self.boxes[*b].close(closed);
                SRet::Closed(items, tags)
            }
            SOp::CallSend { .. } | SOp::CallWait(_) | SOp::CallCheck(_) | SOp::CallDrop(_) => {
                self.call_op(op)
            }
        }
    }

    /// The four operations a recorded `call` is made of.
    fn call_op(&mut self, op: &SOp<M, A>) -> SRet<M, A> {
        match op {
            SOp::CallSend {
                caller,
                b,
                build,
                closed,
            } => self.call_send(*caller, *b, *build, closed),
            SOp::CallWait(caller) => self.call_answer(*caller, true),
            SOp::CallCheck(caller) => self.call_answer(*caller, false),
            SOp::CallDrop(caller) => {
                if let Some(Call::Sent(b, slot)) = self.calls.get(caller).cloned() {
                    let _: Option<A> = self.boxes[b].detach(slot);
                }
                let _: Option<Call<A>> = self.calls.insert(*caller, Call::Done);
                SRet::Unit
            }
            SOp::CloneSender(_)
            | SOp::DropSender(_)
            | SOp::Stop(_)
            | SOp::RecvParked(_)
            | SOp::Answer(..)
            | SOp::PollOne { .. }
            | SOp::PollTake(_)
            | SOp::PollMany { .. }
            | SOp::Give(..)
            | SOp::SendSlot { .. }
            | SOp::Detach(..)
            | SOp::PollAnswer { .. }
            | SOp::Close(..) => unreachable!("not a call's"),
        }
    }

    /// A call's slot and send. A call that would still wait for a slot, or
    /// for room in the queue, has not sent yet.
    fn call_send(
        &mut self,
        caller: usize,
        b: usize,
        build: fn(u32) -> M,
        closed: &A,
    ) -> SRet<M, A> {
        let m = &mut self.boxes[b];
        let call = if m.is_closed() {
            Call::Refused(closed.clone())
        } else {
            let Some(&slot) = m.free.last() else {
                return SRet::WouldBlock;
            };
            if m.count >= m.cap {
                return SRet::WouldBlock;
            }
            let _: Option<u32> = m.free.pop();
            let sent = m.send_slot(slot, None, build(slot));
            assert!(sent.is_ok(), "an open mailbox with room takes the send");
            Call::Sent(b, slot)
        };
        let _: Option<Call<A>> = self.calls.insert(caller, call);
        SRet::Unit
    }

    /// A call's answer: its own if answered, or the closed one.
    fn call_answer(&mut self, caller: usize, blocking: bool) -> SRet<M, A> {
        let waiting = if blocking {
            SRet::WouldBlock
        } else {
            SRet::Pending
        };
        match self.calls.get(&caller).cloned() {
            Some(Call::Refused(a)) => {
                let _: Option<Call<A>> = self.calls.insert(caller, Call::Done);
                SRet::Answer(a)
            }
            Some(Call::Sent(b, slot)) => match self.boxes[b].take_answer(slot) {
                Some(a) => {
                    let _: Option<Call<A>> = self.calls.insert(caller, Call::Done);
                    SRet::Answer(a)
                }
                None => waiting,
            },
            Some(Call::Done) | None => waiting,
        }
    }

    fn poll_many(&mut self, boxes: &[usize], first: usize, take_closed: bool) -> SRet<M, A> {
        let n = boxes.len();
        let all_closed = boxes.iter().all(|&b| self.boxes[b].is_closed());
        if all_closed && !take_closed {
            return SRet::Many(None);
        }
        for k in 0..n {
            let idx = (first + k) % n;
            let m = &mut self.boxes[boxes[idx]];
            if !all_closed && m.is_closed() {
                continue;
            }
            if let Some(slot) = m.free.pop() {
                return SRet::Many(Some((idx, slot)));
            }
        }
        if all_closed {
            SRet::Many(None)
        } else {
            SRet::WouldBlock
        }
    }
}
