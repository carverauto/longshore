// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Where a connection slot is in its life.

/// Where a connection slot is in its life.
#[derive(Clone, Copy, PartialEq, Debug, Hash)]
pub(super) enum State {
    Free,
    /// Reserved for the accept in flight.
    Accepting,
    /// Accepted; the TLS handshake is in progress.
    #[cfg(feature = "tls-core")]
    Handshake,
    RecvHead {
        have: u32,
    },
    RecvBody {
        have: u32,
    },
    SendHead {
        off: u32,
    },
    SendBody {
        off: u32,
    },
    /// Sending `100 Continue` to a request that waits for it before it
    /// sends its body: written at `at` in the head buffer, behind the
    /// request's head of `head_len` bytes and the `extra` of its body that
    /// came with it.
    SendContinue {
        off: u32,
        at: u32,
        head_len: u32,
        extra: u32,
    },
    Stalled,
    Closing,
}
