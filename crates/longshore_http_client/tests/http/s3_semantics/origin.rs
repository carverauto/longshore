// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The in-tree server driven by hand: exact request bytes go out on one
//! connection, kept open, and each answer comes back whole, its head as
//! lines and its body as bytes. Nothing here shares parsing code with
//! the server or the client.

use super::common::*;

const SOCK: Sock = Sock::new(1 + CONNS * 2);
const CONNECT: u64 = 3 << 40;
const SEND: u64 = CONNECT + 1;
const RECV: u64 = CONNECT + 2;

/// The server on a simulated `Io`, with one connection to it.
pub struct Origin {
    w: World,
    /// Bytes of the current answer read into `RX`.
    got: u32,
    connected: bool,
}

/// One answer: its status line, its header lines in order, and its body.
#[derive(Debug)]
pub struct Answer {
    pub status: String,
    pub lines: Vec<String>,
    pub body: Vec<u8>,
}

impl Answer {
    /// The value of the first line named `name`, by case-insensitive name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.lines.iter().find_map(|line| {
            let (n, v) = line.split_once(": ")?;
            n.eq_ignore_ascii_case(name).then_some(v)
        })
    }

    /// The body as text.
    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.body).unwrap()
    }
}

impl Origin {
    /// A server made as the other tests here make it, and a connection to it.
    pub fn new(seed: u64) -> Origin {
        let mut w = world(seed, Faults::default());
        let connect = Op::Connect {
            sock: SOCK,
            addr: ADDR,
        };
        w.io.submit(Token::new(CONNECT), connect).unwrap();
        let mut o = Origin {
            w,
            got: 0,
            connected: false,
        };
        o.drive(&|_, _, connected| connected);
        o
    }

    /// The server, to set up or to look into.
    pub fn server(&mut self) -> &mut Server {
        &mut self.w.server
    }

    /// Send `request` exactly and read the whole answer to it.
    pub fn exchange(&mut self, request: &[u8]) -> Answer {
        self.w.io.buf(TX)[..request.len()].copy_from_slice(request);
        self.got = 0;
        let send = Op::Send {
            sock: SOCK,
            buf: TX,
            off: 0,
            len: request.len() as u32,
            zero_copy: false,
        };
        self.w.io.submit(Token::new(SEND), send).unwrap();
        self.recv();
        self.drive(&|io, got, _| head_end(&io.buf(RX)[..got as usize]).is_some());
        let head_len = head_end(&self.w.io.buf(RX)[..self.got as usize]).unwrap();
        let head = String::from_utf8(self.w.io.buf(RX)[..head_len - 4].to_vec()).unwrap();
        let mut lines: Vec<String> = head.split("\r\n").map(str::to_owned).collect();
        let status = lines.remove(0);
        let code: u16 = status[9..12].parse().unwrap();
        let length = lines
            .iter()
            .find_map(|l| l.strip_prefix("Content-Length: "))
            .map_or(0, |v| v.parse::<usize>().unwrap());
        let bodiless = request.starts_with(b"HEAD ") || matches!(code, 204 | 304);
        let total = head_len + if bodiless { 0 } else { length };
        if (self.got as usize) < total {
            self.recv();
            self.drive(&|_, got, _| got as usize >= total);
        }
        assert_eq!(self.got as usize, total, "bytes past the answer: {status}");
        let body = self.w.io.buf(RX)[head_len..total].to_vec();
        Answer {
            status,
            lines,
            body,
        }
    }

    /// Read more of the answer into `RX`.
    fn recv(&mut self) {
        let recv = Op::Recv {
            sock: SOCK,
            buf: RX,
            off: self.got,
            len: BUF - self.got,
        };
        self.w.io.submit(Token::new(RECV), recv).unwrap();
    }

    /// Run the world until `stop`, given `RX`, the bytes read and whether
    /// the connection is up, says so. A receive is kept in flight until then.
    fn drive(&mut self, stop: &dyn Fn(&mut SimIo, u32, bool) -> bool) {
        let Origin { w, got, connected } = self;
        let World {
            io, server, out, ..
        } = w;
        sealed(|| {
            while !stop(io, *got, *connected) {
                io.tick(true, out).expect("simulation deadlock");
                while let Some(c) = out.pop() {
                    match c.token().get() {
                        HEARTBEAT => io
                            .submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                            .unwrap(),
                        CONNECT => {
                            assert_eq!(c.result(), 0, "connect");
                            *connected = true;
                        }
                        SEND => assert!(c.result() > 0, "send: {}", c.result()),
                        RECV => {
                            assert!(c.result() > 0, "closed before answering: {}", c.result());
                            *got += u32::try_from(c.result()).unwrap();
                            if !stop(io, *got, *connected) {
                                let recv = Op::Recv {
                                    sock: SOCK,
                                    buf: RX,
                                    off: *got,
                                    len: BUF - *got,
                                };
                                io.submit(Token::new(RECV), recv).unwrap();
                            }
                        }
                        _ => assert!(server.on_completion(io, c), "unrouted completion {c:?}"),
                    }
                }
            }
        });
    }
}

/// Where the head in `bytes` ends, after its blank line, if it is whole.
fn head_end(bytes: &[u8]) -> Option<usize> {
    bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|at| at + 4)
}

/// A request with no body: `METHOD target`, then `headers`, one per line.
pub fn request(method: &str, target: &str, headers: &[&str]) -> Vec<u8> {
    with_body(method, target, headers, b"")
}

/// A request with `body`, its length declared.
pub fn with_body(method: &str, target: &str, headers: &[&str], body: &[u8]) -> Vec<u8> {
    let mut r = format!("{method} {target} HTTP/1.1\r\nHost: objects.test\r\n");
    for h in headers {
        r.push_str(h);
        r.push_str("\r\n");
    }
    if !body.is_empty() || method == "PUT" {
        r.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    r.push_str("\r\n");
    let mut bytes = r.into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

/// The request id line of the server's `n`th request.
pub fn request_id(n: u64) -> String {
    format!("x-amz-request-id: sim-request-{n:010}")
}

/// The `NoSuchKey` document naming `key`, written as it is sent.
pub fn no_such_key(key: &str) -> String {
    error_document(
        "NoSuchKey",
        "The specified key does not exist.",
        &format!("<Key>{key}</Key>"),
    )
}

/// An S3 error document with `code` and `message`, and `more` after them.
pub fn error_document(code: &str, message: &str, more: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>{code}</Code>\
         <Message>{message}</Message>{more}</Error>"
    )
}

/// The `Last-Modified` line of every object.
pub const LAST_MODIFIED: &str = "Last-Modified: Wed, 21 Oct 2015 07:28:00 GMT";
