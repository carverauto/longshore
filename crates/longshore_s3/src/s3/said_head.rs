// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The head and body of an operation's last answer as the store sent them,
//! read with [`S3::said_head`](crate::s3::S3::said_head) after
//! [`S3::poll`](crate::s3::S3::poll).

use super::capture::{BodyKept, Kept};

/// The head of the last answer to the operation `poll` returned last, its
/// header lines as received and in order, and where its body is. Every
/// header is here, unless [`SaidHead::complete`] says the head was larger
/// than the room kept for it.
#[derive(Clone, Copy, Debug)]
pub struct SaidHead<'a> {
    /// The status line and the header lines kept, each with its line end.
    head: &'a [u8],
    /// The body, if it was kept: the bytes after the head.
    kept: Kept,
    body: &'a [u8],
}

/// Where an answer's body is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaidBody<'a> {
    /// The whole body, kept with the head: an error document, or the
    /// document a completion or a copy answers with. Empty for an answer
    /// without a body, or no answer.
    Kept(&'a [u8]),
    /// The whole body, `len` bytes, is in the buffer the operation was
    /// given to receive into.
    InBuffer {
        /// Bytes of the body.
        len: u32,
    },
    /// The body was `len` bytes, more than could be kept beside the head
    /// (see [`crate::s3::Config::with_head_capture`] and the HTTP client's
    /// head size); it was read and dropped.
    NotKept {
        /// Bytes of the body.
        len: u32,
    },
}

/// The header lines of an answer, as `(name, value)` in the order they
/// came. A value is as received, without the spaces around it; a header
/// sent on several lines comes once for each.
#[derive(Clone, Debug)]
pub struct SaidHeaders<'a> {
    rest: &'a [u8],
}

impl<'a> SaidHead<'a> {
    pub(super) fn new(bytes: &'a [u8], kept: Kept) -> SaidHead<'a> {
        let (head, body) = bytes.split_at(kept.head_len as usize);
        SaidHead { head, kept, body }
    }

    /// The answer's status, or `None` if the operation had no answer:
    /// nothing was sent, or its last request was not answered.
    #[must_use]
    pub fn status(&self) -> Option<u16> {
        (self.kept.status != 0).then_some(self.kept.status)
    }

    /// Whether every header line of the answer is here. When the head was
    /// larger than the room kept for it, the lines that fit are given and
    /// this is false: the rest were not kept.
    #[must_use]
    pub fn complete(&self) -> bool {
        self.kept.complete
    }

    /// The header lines, in the order they came.
    #[must_use]
    pub fn headers(&self) -> SaidHeaders<'a> {
        // The status line is not a header.
        let start = self
            .head
            .windows(2)
            .position(|w| w == b"\r\n")
            .map_or(self.head.len(), |at| at + 2);
        SaidHeaders {
            rest: &self.head[start..],
        }
    }

    /// The value of the first line of header `name`, in any case.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&'a [u8]> {
        self.headers()
            .find(|(n, _)| n.eq_ignore_ascii_case(name.as_bytes()))
            .map(|(_, v)| v)
    }

    /// The head's bytes as received and kept: the status line, then each
    /// header line with its line end, then, if it is complete, the blank
    /// line.
    #[must_use]
    pub fn raw(&self) -> &'a [u8] {
        self.head
    }

    /// Where the answer's body is.
    #[must_use]
    pub fn body(&self) -> SaidBody<'a> {
        match self.kept.body {
            BodyKept::Here(_) => SaidBody::Kept(self.body),
            BodyKept::InBuffer(len) => SaidBody::InBuffer { len },
            BodyKept::NotKept(len) => SaidBody::NotKept { len },
        }
    }
}

impl<'a> Iterator for SaidHeaders<'a> {
    type Item = (&'a [u8], &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        // The HTTP client accepted these lines, so each is `name:value`
        // with a line end, and the blank line ends the head.
        let end = self.rest.windows(2).position(|w| w == b"\r\n")?;
        let line = &self.rest[..end];
        self.rest = &self.rest[end + 2..];
        // No other control byte than a tab is in an accepted line, so
        // trimming ASCII whitespace trims the spaces and tabs around a value.
        let colon = line.iter().position(|b| *b == b':')?;
        Some((&line[..colon], line[colon + 1..].trim_ascii()))
    }
}
