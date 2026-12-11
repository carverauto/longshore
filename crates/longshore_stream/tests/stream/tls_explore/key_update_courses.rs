// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The courses the client and the server of `KeyUpdateWorld` follow, and the
//! steps that move each along its course.

use super::{
    client_message, server_reply, KeyUpdateWorld, CLIENT, C_CLOSE, C_RX, C_TX, PIECE, REPLY_LEN,
    SERVER, S_CLOSE, S_RX,
};
use crate::world::LEN;
use longshore_common::io::{Io, Op};
use longshore_stream::{Step, TlsError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ClientCourse {
    Handshaking,
    SendingFirst,
    Updating,
    SendingSecond,
    ReadingReply,
    Closing,
    Finished,
    Tls(TlsError),
    Cut(i32),
    Stalled,
}

impl ClientCourse {
    pub(super) fn ended(self) -> bool {
        !matches!(
            self,
            ClientCourse::Handshaking
                | ClientCourse::SendingFirst
                | ClientCourse::Updating
                | ClientCourse::SendingSecond
                | ClientCourse::ReadingReply
                | ClientCourse::Closing
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ServerCourse {
    Handshaking,
    ReadingData,
    Replying,
    ReadingClose,
    Finished,
    Tls(TlsError),
    Cut(i32),
    Stalled,
}

impl ServerCourse {
    pub(super) fn ended(self) -> bool {
        !matches!(
            self,
            ServerCourse::Handshaking
                | ServerCourse::ReadingData
                | ServerCourse::Replying
                | ServerCourse::ReadingClose
        )
    }
}

impl KeyUpdateWorld {
    pub(super) fn client_step(&mut self, mut step: Step) -> Result<(), String> {
        loop {
            self.c = match (self.c, step) {
                (_, Step::Pending) => return Ok(()),
                (_, Step::Tls(e)) => ClientCourse::Tls(e),
                (_, Step::Done(r)) if r < 0 => ClientCourse::Cut(r),
                (ClientCourse::Handshaking, Step::Done(_)) => ClientCourse::SendingFirst,
                (ClientCourse::SendingFirst, Step::Done(_)) => ClientCourse::Updating,
                (ClientCourse::Updating, Step::Done(_)) => ClientCourse::SendingSecond,
                (ClientCourse::SendingSecond, Step::Done(_)) => ClientCourse::ReadingReply,
                (ClientCourse::ReadingReply, Step::Done(0)) => ClientCourse::Cut(0),
                (ClientCourse::ReadingReply, Step::Done(n)) => {
                    let n = n.unsigned_abs();
                    let (from, to) = (self.c_got as usize, (self.c_got + n) as usize);
                    if to > REPLY_LEN as usize
                        || self.io.buf(C_RX)[from..to] != server_reply()[from..to]
                    {
                        return Err(format!("client reply mismatch {from}..{to}"));
                    }
                    self.c_got += n;
                    if self.c_got == REPLY_LEN {
                        // RFC 8446 §4.6.3: the server MUST have rotated its tx keys before
                        // sending application data after receiving KeyUpdate(update_requested).
                        if self.client.rx_key_updates() == 0 {
                            return Err("server replied without reciprocal KeyUpdate".to_string());
                        }
                        ClientCourse::Closing
                    } else {
                        ClientCourse::ReadingReply
                    }
                }
                (ClientCourse::Closing, Step::Done(_)) => ClientCourse::Finished,
                (c, Step::Done(_)) => c,
            };
            match self.c {
                ClientCourse::SendingFirst => {
                    self.client.send(&mut self.io, C_TX, 0, LEN, 4096);
                    return Ok(());
                }
                ClientCourse::Updating => {
                    step = self.client.send_key_update(&mut self.io, true);
                }
                ClientCourse::SendingSecond => {
                    self.client.send(&mut self.io, C_TX, LEN, LEN, 4096);
                    return Ok(());
                }
                ClientCourse::ReadingReply => {
                    step = self
                        .client
                        .recv(&mut self.io, C_RX, self.c_got, REPLY_LEN - self.c_got);
                }
                ClientCourse::Closing => {
                    self.client.send_alert(&mut self.io, C_TX, 2 * LEN, 1, 0);
                    return Ok(());
                }
                ClientCourse::Finished
                | ClientCourse::Tls(_)
                | ClientCourse::Cut(_)
                | ClientCourse::Stalled => {
                    self.io
                        .submit(C_CLOSE, Op::Close { sock: CLIENT })
                        .expect("close");
                    return Ok(());
                }
                ClientCourse::Handshaking => return Ok(()),
            }
        }
    }

    pub(super) fn server_step(&mut self, mut step: Step) -> Result<(), String> {
        loop {
            self.s = match (self.s, step) {
                (_, Step::Pending) => return Ok(()),
                (_, Step::Tls(e)) => ServerCourse::Tls(e),
                (_, Step::Done(r)) if r < 0 => ServerCourse::Cut(r),
                (ServerCourse::Handshaking, Step::Done(_)) => ServerCourse::ReadingData,
                (ServerCourse::ReadingData, Step::Done(0)) => ServerCourse::Cut(0),
                (ServerCourse::ReadingData, Step::Done(n)) => {
                    let n = n.unsigned_abs();
                    let (from, to) = (self.s_got as usize, (self.s_got + n) as usize);
                    if to > 2 * LEN as usize
                        || self.io.buf(S_RX)[from..to] != client_message()[from..to]
                    {
                        return Err(format!("server data mismatch {from}..{to}"));
                    }
                    self.s_got += n;
                    if self.s_got == 2 * LEN {
                        ServerCourse::Replying
                    } else {
                        ServerCourse::ReadingData
                    }
                }
                (ServerCourse::Replying, Step::Done(_)) => ServerCourse::ReadingClose,
                (ServerCourse::ReadingClose, Step::Done(0)) if self.server.peer_closed() => {
                    ServerCourse::Finished
                }
                (ServerCourse::ReadingClose, Step::Done(_)) => ServerCourse::Cut(0),
                (s, Step::Done(_)) => s,
            };
            match self.s {
                ServerCourse::ReadingData => {
                    let max = PIECE.min(2 * LEN - self.s_got);
                    step = self.server.recv(&mut self.io, S_RX, self.s_got, max);
                }
                ServerCourse::Replying => {
                    self.server
                        .send(&mut self.io, S_RX, 2 * LEN, REPLY_LEN, 4096);
                    return Ok(());
                }
                ServerCourse::ReadingClose => {
                    step = self.server.recv(&mut self.io, S_RX, 0, PIECE);
                }
                ServerCourse::Finished
                | ServerCourse::Tls(_)
                | ServerCourse::Cut(_)
                | ServerCourse::Stalled => {
                    self.io
                        .submit(S_CLOSE, Op::Close { sock: SERVER })
                        .expect("close");
                    return Ok(());
                }
                ServerCourse::Handshaking => return Ok(()),
            }
        }
    }
}
