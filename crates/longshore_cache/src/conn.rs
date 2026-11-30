// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A connection slot: where it is in its life, and what the backend still
//! owes it.

use crate::refusal::Refusal;

/// The kinds of operation a connection has, each the place of its token
/// among the connection's eight and a bit of [`Conn::flying`].
pub(crate) const K_RECV: u64 = 0;
pub(crate) const K_SEND: u64 = 1;
pub(crate) const K_CLOSE: u64 = 2;
/// The listener's accept, among the listener's eight.
pub(crate) const K_ACCEPT: u64 = 3;

/// Where a connection slot is in its life.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum State {
    /// No connection.
    Free,
    /// Kept for the accept in flight.
    Accepting,
    /// Reading a request head: `have` bytes of it are in the receive
    /// buffer.
    Head { have: u32 },
    /// Sending an answer of `len` bytes from the answer buffer: `off` of
    /// them are sent.
    Answer { off: u32, len: u32 },
    /// Closing: free once the close, and whatever else was in flight, has
    /// completed.
    Closing,
}

/// An operation that found no room at the backend, to be submitted from
/// `poll`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Want {
    Nothing,
    Recv,
    Send,
    Close,
}

/// A connection slot.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Conn {
    pub(crate) state: State,
    /// The operations in flight on the socket, a bit a kind.
    pub(crate) flying: u8,
    pub(crate) want: Want,
    /// Bytes of the next request already in the receive buffer, behind
    /// the one being answered; moved to its start.
    pub(crate) ahead: u32,
    /// What the answer being sent says.
    pub(crate) answer: Refusal,
    /// Close once the answer is sent.
    pub(crate) close_after: bool,
}

impl Conn {
    /// A slot with no connection.
    pub(crate) const FREE: Conn = Conn {
        state: State::Free,
        flying: 0,
        want: Want::Nothing,
        ahead: 0,
        answer: Refusal::Busy,
        close_after: false,
    };

    /// A slot whose connection has just been accepted.
    pub(crate) const FRESH: Conn = Conn {
        state: State::Head { have: 0 },
        ..Conn::FREE
    };
}

/// The bit of `kind` in [`Conn::flying`].
pub(crate) const fn bit(kind: u64) -> u8 {
    1 << kind
}
