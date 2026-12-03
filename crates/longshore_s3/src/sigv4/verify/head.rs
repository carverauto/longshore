// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The received request head a signature is verified against.

use longshore_http_client::head::RequestHead;

/// A received request head, as verification reads it: the method, the
/// target as it came, and each value of a header.
pub trait Head {
    /// The method, such as `GET`.
    fn method(&self) -> &[u8];
    /// The request target as received: the path, and the query after `?`.
    fn target(&self) -> &[u8];
    /// The `nth` value of a header, by case-insensitive name, in the order
    /// the lines came, without the whitespace around it.
    fn header<'s>(&'s self, name: &'s str, nth: usize) -> Option<&'s [u8]>;
}

/// A head parsed in place by
/// [`parse_request`](longshore_http_client::head::parse_request), with the
/// buffer it lies in.
#[derive(Clone, Copy, Debug)]
pub struct Received<'a> {
    head: &'a RequestHead,
    buf: &'a [u8],
}

impl<'a> Received<'a> {
    /// `head`, parsed from `buf`.
    #[inline]
    #[must_use]
    pub const fn new(head: &'a RequestHead, buf: &'a [u8]) -> Received<'a> {
        Received { head, buf }
    }
}

impl Head for Received<'_> {
    fn method(&self) -> &[u8] {
        self.head.method(self.buf)
    }

    fn target(&self) -> &[u8] {
        self.head.target(self.buf)
    }

    fn header<'s>(&'s self, name: &'s str, nth: usize) -> Option<&'s [u8]> {
        self.head.fields().headers(self.buf, name).nth(nth)
    }
}
