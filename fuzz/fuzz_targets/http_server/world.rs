// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The world of `http_server`: the server on the simulator, a client
//! that connects for each request and hangs up after its answer, and the
//! checks of each answer.

use super::*;

pub struct World {
    io: SimIo,
    server: Server,
    out: Completions,
    /// The last upload id the server gave.
    pub upload: Vec<u8>,
    /// The tag of object `a`, as stored.
    pub etag: Vec<u8>,
}

/// What came back for a request.
struct Got {
    /// The first answer that is not `100 Continue`, if it came whole.
    answer: Option<Answer>,
    /// Bytes came after it.
    more: bool,
}

/// Where the answer at the start of `bytes` ends, once it is whole: its
/// status, the length of its head and its whole length. What the client
/// reads is HTTP.
fn whole(bytes: &[u8], bodiless: bool) -> Option<(u16, usize, usize)> {
    let head = parse_response(bytes, BUF as usize).expect("not an HTTP answer")?;
    let len = head.fields().head_len();
    let body = if bodiless || matches!(head.status(), 100 | 204 | 304) {
        0
    } else {
        head.fields().content_length().unwrap_or(0) as usize
    };
    (bytes.len() >= len + body).then_some((head.status(), len, len + body))
}

impl World {
    /// The server holding `a` and `deny/b`, refusing to erase under
    /// `deny/`, and keeping versions if `versions`.
    pub fn new(versions: bool) -> World {
        let mut io = SimIo::new(LIMITS, 1, Faults::NONE);
        let config = ServerConfig::builder(Sock::new(0), 1, 1, 0, BUF, SERVER_AT)
            .head_max(4096)
            .objects_max(4)
            .build()
            .expect("the server's configuration");
        let mut server = Server::new(config);
        let _: SocketAddr = server.start(&mut io, ADDR).expect("the server listens");
        server.deny_erase("deny/");
        if versions {
            server.keep_versions();
        }
        let etag = server.store_object("/a", OBJECT).expect("stored").to_vec();
        let _: &[u8] = server.store_object("/deny/b", OBJECT).expect("stored");
        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
            .expect("the timer");
        World {
            io,
            server,
            out: Completions::new(16),
            upload: b"sim-upload-0".to_vec(),
            etag,
        }
    }

    fn submit(&mut self, token: u64, op: Op) {
        self.io
            .submit(Token::new(token), op)
            .expect("room for the op");
    }

    fn send(&mut self, off: u32, len: u32) {
        let op = Op::Send {
            sock: SOCK,
            buf: TX,
            off,
            len: len - off,
            zero_copy: false,
        };
        self.submit(SEND, op);
    }

    fn recv(&mut self, off: u32) {
        let op = Op::Recv {
            sock: SOCK,
            buf: RX,
            off,
            len: BUF - off,
        };
        self.submit(RECV, op);
    }

    /// One tick, its completions handed out: the client's to `client`,
    /// the others to the server. Whether anything but the heartbeat
    /// completed.
    fn tick(&mut self, client: &mut dyn FnMut(&mut World, u64, i32)) -> bool {
        self.io
            .tick(true, &mut self.out)
            .expect("the simulator goes on");
        let mut moved = false;
        while let Some(c) = self.out.pop() {
            let token = c.token().get();
            moved |= token != HEARTBEAT;
            if token == HEARTBEAT {
                self.submit(HEARTBEAT, Op::Timeout { nanos: 10 * MS });
            } else if (CONNECT..=CLOSE).contains(&token) {
                client(self, token, c.result());
            } else {
                assert!(
                    self.server.on_completion(&mut self.io, c),
                    "a completion nobody's"
                );
            }
        }
        moved
    }

    /// Connect, send `bytes`, and read until the answer is whole, the
    /// server hangs up, or nothing has moved for `IDLE` heartbeats; then
    /// hang up.
    fn exchange(&mut self, bytes: &[u8], bodiless: bool) -> Got {
        let len = bytes.len().min(BUF as usize);
        self.io.buf(TX)[..len].copy_from_slice(&bytes[..len]);
        let len = len as u32;
        self.submit(
            CONNECT,
            Op::Connect {
                sock: SOCK,
                addr: ADDR,
            },
        );
        // Sent, read, where the answer starts, its end once whole, open.
        let mut at = (0u32, 0u32, 0usize, None, true);
        let (mut sending, mut receiving) = (false, false);
        let mut idle = 0;
        while idle < IDLE {
            let moved = self.tick(&mut |w, token, result| match token {
                CONNECT => {
                    assert!(result >= 0, "the connect failed: {result}");
                    w.send(0, len);
                    w.recv(0);
                    (sending, receiving) = (true, true);
                }
                SEND => {
                    at.0 += u32::try_from(result).unwrap_or(len);
                    sending = at.0 < len && result > 0;
                    if sending {
                        w.send(at.0, len);
                    }
                }
                _ => {
                    receiving = false;
                    let Ok(n @ 1..) = u32::try_from(result) else {
                        at.4 = false;
                        return;
                    };
                    at.1 += n;
                    while at.3.is_none() {
                        let read = &w.io.peek(RX)[at.2..at.1 as usize];
                        match whole(read, bodiless) {
                            Some((100, _, end)) => at.2 += end,
                            Some(found) => at.3 = Some(found),
                            None => break,
                        }
                    }
                    if at.3.is_none() && at.1 < BUF {
                        w.recv(at.1);
                        receiving = true;
                    }
                }
            });
            if at.3.is_some() || !at.4 {
                break;
            }
            idle = if moved { 0 } else { idle + 1 };
        }
        let (read, from) = (at.1 as usize, at.2);
        let answer = at.3.map(|(status, head_len, end)| Answer {
            status,
            head_len,
            bytes: self.io.peek(RX)[from..from + end].to_vec(),
        });
        let more = answer.as_ref().is_some_and(|a| read > from + a.bytes.len());
        self.hang_up(u8::from(sending) + u8::from(receiving));
        Got { answer, more }
    }

    /// Close the client's socket, and wait for it and for the `busy`
    /// operations it had in flight; then for the server to let go of its
    /// end.
    fn hang_up(&mut self, busy: u8) {
        self.submit(CLOSE, Op::Close { sock: SOCK });
        let (mut closed, mut busy) = (false, busy);
        for _ in 0..TICKS {
            let _: bool = self.tick(&mut |_, token, _| match token {
                CLOSE => closed = true,
                _ => busy -= 1,
            });
            if closed && busy == 0 && self.server.open_connections() == 0 {
                return;
            }
        }
        panic!("the connection did not end");
    }

    /// Send `a`, and check what comes back.
    pub fn check(&mut self, a: &Asked) {
        let bytes = a.bytes();
        let got = self.exchange(&bytes, a.method == "HEAD");
        let Some(answer) = got.answer else {
            assert!(
                a.raw.is_some() || bytes.len() > BUF as usize,
                "a whole request was not answered"
            );
            return;
        };
        assert!(
            STATUSES.contains(&answer.status),
            "status {}",
            answer.status
        );
        refusal(&answer);
        if a.raw.is_some() {
            return;
        }
        assert!(!got.more, "bytes past the answer");
        judged(a, &answer);
        overrides(a, &answer);
        named(a, &answer);
        if answer.status == 200 && a.target == b"/a?uploads=" {
            let id = between(answer.body(), b"<UploadId>", b"</UploadId>");
            self.upload = id.first().expect("an upload id").to_vec();
        }
        if answer.status == 200 && a.method == "PUT" && a.target == b"/a?tagging" {
            let get = Asked {
                method: "GET",
                target: a.target.clone(),
                headers: Vec::new(),
                body: Vec::new(),
                raw: None,
            };
            let back = self.exchange(&get.bytes(), false).answer;
            let back = back.expect("the tags are given back");
            assert_eq!(back.status, 200);
            assert_eq!(back.body(), &a.body[..], "tags given back otherwise");
        }
    }
}

/// Whether `answer` is an object read back: its answer describes it with
/// `Last-Modified`, and it carries the bytes it was stored with, which
/// may be anything, any document of the server's among them.
fn read_back(answer: &Answer) -> bool {
    answer.status < 400 && answer.header("last-modified").is_some()
}

/// An error answer is an error document whose code goes with its
/// status; any other answer the server writes is not one, and an object
/// read back is no answer of the server's own.
fn refusal(answer: &Answer) {
    if read_back(answer) {
        return;
    }
    let body = answer.body();
    let root = find(body, b"?>").map_or(body, |at| &body[at + 2..]);
    let is_error = root.trim_ascii_start().starts_with(b"<Error>");
    if answer.status < 400 {
        assert!(!is_error, "an error document with {}", answer.status);
        return;
    }
    if body.is_empty() {
        return;
    }
    assert!(is_error, "a refusal that is not an error document");
    let code = between(body, b"<Code>", b"</Code>");
    let code = code.first().expect("an error document with no code");
    let known = CODES
        .iter()
        .find(|(c, _)| c.as_bytes() == *code)
        .unwrap_or_else(|| panic!("an unknown code {}", String::from_utf8_lossy(code)));
    assert_eq!(known.1, answer.status, "{} with {}", known.0, answer.status);
}

/// 304 and 412 come only with a condition, 206 and 416 only with a
/// range or a part.
fn judged(a: &Asked, answer: &Answer) {
    let has = |name| a.header(name).is_some();
    match answer.status {
        304 => {
            assert!(matches!(a.method, "GET" | "HEAD"));
            assert!(has("if-none-match") || has("if-modified-since"));
        }
        412 => assert!(CONDITIONS.iter().any(|c| has(c))),
        206 | 416 => assert!(has("range") || find(&a.target, b"part").is_some()),
        _ => {}
    }
}

/// An object served with `response-*` values carries each as asked:
/// the last one given, when it was sent without percent-encoding.
/// `?tagging` asks for the object's tag set instead (GetObjectTagging),
/// which S3 answers with a document and no `response-*` headers.
fn overrides(a: &Asked, answer: &Answer) {
    let served = matches!(answer.status, 200 | 206) && matches!(a.method, "GET" | "HEAD");
    let Some(at) = a.target.iter().position(|b| *b == b'?') else {
        return;
    };
    let query = &a.target[at + 1..];
    let tags = query
        .split(|b| *b == b'&')
        .any(|pair| pair.split(|b| *b == b'=').next() == Some(&b"tagging"[..]));
    if !served || tags {
        return;
    }
    for (param, header) in OVERRIDES {
        let last = query
            .split(|b| *b == b'&')
            .filter_map(|pair| pair.strip_prefix(param)?.strip_prefix(b"="))
            .last();
        let Some(value) = last.filter(|v| !v.contains(&b'%')) else {
            continue;
        };
        let carried = answer.header(header);
        assert_eq!(carried, Some(value.trim_ascii()), "{header}");
    }
}

/// A key a document names is the request's: the key of `NoSuchKey` and
/// of a new upload, as its path gave it, and a key a batch delete
/// refuses, one its body named. An object read back names nothing, even
/// when the bytes it was stored with look like such a document.
fn named(a: &Asked, answer: &Answer) {
    if read_back(answer) {
        return;
    }
    let body = answer.body();
    let path = a.target.split(|b| *b == b'?').next().unwrap_or_default();
    let path = path.strip_prefix(b"/").unwrap_or(path);
    let names = find(body, b"<Code>NoSuchKey</Code>").is_some()
        || find(body, b"<InitiateMultipartUploadResult>").is_some();
    if names && !path.contains(&b'%') {
        for key in between(body, b"<Key>", b"</Key>") {
            assert_eq!(unescape(key).as_deref(), Some(path), "the key named");
        }
    }
    if find(body, b"<DeleteResult>").is_some() {
        let asked: Vec<_> = between(&a.body, b"<Key>", b"</Key>")
            .into_iter()
            .filter_map(unescape)
            .collect();
        for key in between(body, b"<Error><Key>", b"</Key>") {
            let key = unescape(key).expect("a refused key reads");
            assert!(asked.contains(&key), "a key not asked for");
            assert!(key.starts_with(b"deny/"), "a key refused that may go");
        }
    }
}
