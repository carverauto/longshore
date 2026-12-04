// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A connection slot: where it is in its life, the read it answers or
//! the call it relays, the pieces of that answer's body on their way, and
//! what the backend still owes it.

use crate::answer::ReadStatus;
use crate::fill::Waiter;
use crate::forget::Forgets;
use crate::refusal::Refusal;
use crate::request::{Kind, Span};
use crate::store::Version;
use longshore_common::io::extents::Extent;

/// The kinds of operation a connection has, each the place of its token
/// among the connection's and a bit of [`Conn::flying`].
pub(crate) const K_RECV: u64 = 0;
pub(crate) const K_SEND: u64 = 1;
pub(crate) const K_CLOSE: u64 = 2;
/// The listener's accept, among the listener's.
pub(crate) const K_ACCEPT: u64 = 3;
/// The cache's timer, among the listener's.
pub(crate) const K_TIMER: u64 = 4;
/// The send of piece `j` of a window is kind `K_PART + j`.
pub(crate) const K_PART: u64 = 8;

/// Where a connection slot is in its life.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum State {
    /// No connection.
    Free,
    /// Kept for the accept in flight.
    Accepting,
    /// Reading a request head: `have` bytes of it are in the receive
    /// buffer.
    Head {
        have: u32,
    },
    /// A read of a path the cache does not know: it waits for the fills
    /// to learn what is there.
    Sight(Waiter),
    /// A read of an object the cache knows: the first piece of its body
    /// is on its way, and its head waits for it.
    Wait,
    /// Sending an answer's head, or an answer of the cache's own, of
    /// `len` bytes from the answer buffer: `off` of them are sent.
    Answer {
        off: u32,
        len: u32,
    },
    /// Sending the pieces of an answer's body, in order.
    Body,
    /// A call whose head is whole, `have` bytes of the receive buffer,
    /// waits for a chunk of the store for its body or its listing: its
    /// body is left in the socket, and its head read again at the next
    /// poll.
    Chunk {
        have: u32,
    },
    /// Receiving the body of a call relayed to the origin into its
    /// write's chunk: `have` bytes of it are there.
    Inbound {
        have: u32,
    },
    /// A call relayed to the origin: its answer is awaited.
    Relay,
    /// Sending a listing's document from its write's chunk, after the
    /// answer's head: `off` of its `len` bytes are sent.
    Doc {
        off: u32,
        len: u32,
    },
    /// Closing: free once the close, and whatever else was in flight, has
    /// completed.
    /// Relaying its request to the shard that owns its key, and the
    /// answer back (`hop`).
    Hop,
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
    /// An operation of this kind of the relay to the owner of a key.
    Hop(u8),
}

/// What the answer being sent is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Answer {
    /// A refusal of the cache's own.
    Refused(Refusal),
    /// The answer to a read.
    Read(ReadStatus),
    /// The answer to a call relayed to the origin, with this status.
    Relayed(u16),
    /// `100 Continue`, to a client that waits for it before its body.
    Continue,
    /// `204 No Content`, to a client's notice that it wrote an object
    /// at the origin.
    Noticed,
    /// The node's shards, or the cluster's map, asked of it.
    Shards,
    /// The owner's answer to a request relayed to it, with this status.
    Hopped(u16),
}

/// The read a connection answers: the object, the bytes of it sent, and
/// how far its pieces are.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Read {
    pub(crate) origin: u16,
    /// The key's length, at the start of the connection's room for one.
    pub(crate) key_len: u32,
    /// A HEAD: no body is sent.
    pub(crate) bodiless: bool,
    /// The version the body is of, and the object's size.
    pub(crate) version: Version,
    pub(crate) size: u64,
    /// The bytes of the body: `first..=last` of the object.
    pub(crate) first: u64,
    pub(crate) last: u64,
    pub(crate) status: ReadStatus,
    /// The body's pieces, a block's part each; those given a place in
    /// the window; and those sent whole, in order.
    pub(crate) count: u32,
    pub(crate) placed: u32,
    pub(crate) sent: u32,
    /// Times the read started over.
    pub(crate) tries: u8,
    /// Relayed without caching: from the origin, through chunks the
    /// cache lets go of once sent, entering nothing in the store.
    pub(crate) pass: bool,
    /// The origin has answered this read about its path: what the store
    /// knows now is served without asking again.
    pub(crate) asked: bool,
    /// The length of the ETag of a read relayed without caching, in the
    /// connection's room for one.
    pub(crate) etag_len: u8,
    /// The length of the lines that describe the object of a read
    /// relayed without caching, in the connection's room for them.
    pub(crate) heads_len: u32,
    /// The client asked for the object's checksums
    /// (`x-amz-checksum-mode: ENABLED`).
    pub(crate) checksums: bool,
    /// Nothing of it is served from the tiers or kept: of a version or a
    /// part, with overrides, with a customer's key, or of an object the
    /// origin refused to the cache. Relayed, its answer the origin's.
    pub(crate) uncached: bool,
    /// The status of the origin's answer to the HEAD a read relayed
    /// without caching began with: the status of the read's answer.
    pub(crate) said_status: u16,
    /// The read was sent on to the origin whole, and is answered as the
    /// origin answered it.
    pub(crate) forwarded: bool,
    /// A `GetPart`, relayed without caching: probed by its first byte
    /// instead of a HEAD, which S3 has no form of for it, and its blocks
    /// fetched by range alone, as S3 refuses conditions on it.
    pub(crate) get_part: bool,
}

impl Read {
    pub(crate) const NONE: Read = Read {
        origin: 0,
        key_len: 0,
        bodiless: false,
        // No version is numbered 0.
        version: Version(0),
        size: 0,
        first: 0,
        last: 0,
        status: ReadStatus::Ok,
        count: 0,
        placed: 0,
        sent: 0,
        tries: 0,
        pass: false,
        asked: false,
        etag_len: 0,
        heads_len: 0,
        checksums: false,
        uncached: false,
        said_status: 0,
        forwarded: false,
        get_part: false,
    };
}

/// Where the document of the origin's answer to a call is, for the
/// client's answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Doc {
    /// It has none, or the cache writes its own.
    None,
    /// Of this many bytes, in the connection's room behind the answer's
    /// header lines.
    Room(u32),
    /// In the call's chunk, `len` bytes of it: a listing's, or a
    /// refusal's that the room does not hold. It follows the head.
    Chunk,
    /// The origin's store did not keep it whole, or nothing here holds
    /// it.
    Lost,
}

/// A call a connection relays to the origin: a write, or a listing.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Write {
    /// The call; [`Kind::Other`] for none.
    pub(crate) kind: Kind,
    pub(crate) origin: u16,
    /// The key's length, at the start of the connection's room for one:
    /// the object's, or the prefix a listing asks for.
    pub(crate) key_len: u32,
    /// The chunk the body is received into and stored from, or the
    /// listing's document lands in: held for the call.
    pub(crate) chunk: Option<Extent>,
    /// The body's length, as its head declared it; a listing's document's,
    /// once it came.
    pub(crate) len: u32,
    /// Only if nothing is at the key: `If-None-Match: *`.
    pub(crate) no_clobber: bool,
    /// Where the upload's id is in the request's target, for a part, a
    /// completion and an abort.
    pub(crate) upload: Option<Span>,
    /// Counted among the origin's calls in progress: from its admission
    /// to the origin's answer.
    pub(crate) counted: bool,
    /// At the origin: the origin's store has it in progress.
    pub(crate) relaying: bool,
    /// Another write of the key was at the origin with it, or a client
    /// said it wrote the key there: what the origin answered is not
    /// kept, as the order of the two is not known.
    pub(crate) overlapped: bool,
    /// The cache's count of writes answered when the call was sent: a
    /// listing that comes back after another write was answered
    /// teaches nothing.
    pub(crate) wrote: u32,
    /// The length of the header lines of the origin's answer passed on,
    /// at the start of the connection's room for them; `HEADS_UNKNOWN`
    /// when they did not come whole or do not fit.
    pub(crate) said_len: u32,
    /// Where the document of the origin's answer is.
    pub(crate) doc: Doc,
    /// The chunk the answer to a call sent on whole lands in: apart from
    /// the body's, which an attempt sent again must still find whole.
    pub(crate) into: Option<Extent>,
    /// What of the store a call sent on whole changes at the origin.
    pub(crate) forgets: Forgets,
    /// The status of the origin's answer, once it came; 0 before, or if
    /// none came.
    pub(crate) said_status: u16,
    /// The `Content-Length` of the origin's answer, for one without a
    /// body: to a HEAD, a 204 or a 304.
    pub(crate) said_length: Option<u64>,
    /// The write is under a customer's key (SSE-C): what it stores the
    /// cache cannot read without the key, and keeps nothing of.
    pub(crate) customer_key: bool,
    /// A body of more than a block, relayed as it arrives.
    pub(crate) stream: Option<crate::stream::Streamed>,
}

impl Write {
    pub(crate) const NONE: Write = Write {
        kind: Kind::Other,
        origin: 0,
        key_len: 0,
        chunk: None,
        len: 0,
        no_clobber: false,
        upload: None,
        counted: false,
        relaying: false,
        overlapped: false,
        wrote: 0,
        said_len: 0,
        doc: Doc::None,
        into: None,
        forgets: Forgets::Nothing,
        said_status: 0,
        said_length: None,
        customer_key: false,
        stream: None,
    };

    /// The chunks the call holds itself: its body's, or the one a body
    /// relayed as it arrives is received into; and the one its answer
    /// lands in. Those of such a body's pieces at the origin are the
    /// cache's `rings`.
    pub(crate) fn chunks(&self) -> impl Iterator<Item = Extent> {
        [self.chunk, self.into].into_iter().flatten()
    }

    /// Whether the call may change what is at its key, or keys, at the
    /// origin: the reads of them are relayed while it is there, and what
    /// the store holds of them is forgotten after.
    pub(crate) const fn changes(&self) -> bool {
        crate::relayed::changes(self.kind) || !matches!(self.forgets, Forgets::Nothing)
    }

    /// Whether the call takes a body. Read by the digest only.
    #[cfg(feature = "sim")]
    pub(crate) const fn has_body(&self) -> bool {
        matches!(
            self.kind,
            Kind::PutObject | Kind::UploadPart { .. } | Kind::CompleteMultipart
        )
    }
}

/// A connection slot.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Conn {
    pub(crate) state: State,
    /// The operations in flight on the socket, a bit a kind.
    pub(crate) flying: u32,
    pub(crate) want: Want,
    /// The length of the head being answered, at the start of the
    /// receive buffer.
    pub(crate) head_len: u32,
    /// Bytes of the next request already in the receive buffer, behind
    /// the head being answered.
    pub(crate) ahead: u32,
    /// What the answer being sent says.
    pub(crate) answer: Answer,
    /// Close once the answer is sent.
    pub(crate) close_after: bool,
    /// When the bound running on the connection began, on the time
    /// `poll` was given; 0 until a poll says.
    pub(crate) since: u64,
    pub(crate) read: Read,
    pub(crate) write: Write,
    /// Accepted on the shard's Unix-domain socket: in the clear, whether
    /// or not the cache serves TLS.
    pub(crate) clear: bool,
}

impl Conn {
    /// A slot with no connection.
    pub(crate) const FREE: Conn = Conn {
        state: State::Free,
        flying: 0,
        want: Want::Nothing,
        head_len: 0,
        ahead: 0,
        answer: Answer::Refused(Refusal::Busy),
        close_after: false,
        since: 0,
        read: Read::NONE,
        write: Write::NONE,
        clear: false,
    };

    /// A slot whose connection has just been accepted.
    pub(crate) const FRESH: Conn = Conn {
        state: State::Head { have: 0 },
        ..Conn::FREE
    };
}

/// Where a piece of an answer's body is on its way out.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum At {
    /// No piece.
    Empty,
    /// Its block is to be found: looked for again at the next poll.
    Due,
    /// Its block is being fetched from the origin.
    Fetching(Waiter),
    /// Its block is being fetched from the origin for a read relayed
    /// without caching, into the chunk its connection's call holds.
    Passing,
    /// Its block is being read from disk into the chunk, which the piece
    /// holds.
    Reading(Extent),
    /// Its block is in the chunk, which the piece holds.
    Ready(Extent),
    /// Its send is in flight, and has not said how much it took.
    Sending(Extent),
    /// Its send was taken short: the rest is sent when the send's last
    /// completion has come.
    Short(Extent),
    /// Its bytes are all taken: it waits for the last completion of its
    /// send to let go of the chunk.
    Taken(Extent),
}

impl At {
    /// The chunk the piece holds, if it holds one.
    pub(crate) const fn chunk(self) -> Option<Extent> {
        match self {
            At::Reading(c) | At::Ready(c) | At::Sending(c) | At::Short(c) | At::Taken(c) => Some(c),
            At::Empty | At::Due | At::Fetching(_) | At::Passing => None,
        }
    }

    /// Whether a send of the piece is in flight.
    pub(crate) const fn flying(self) -> bool {
        matches!(self, At::Sending(_) | At::Short(_) | At::Taken(_))
    }
}

/// A piece of an answer's body in the window: one block's part of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Part {
    pub(crate) at: At,
    pub(crate) block: u32,
    /// Where in the block its bytes start, how many there are, and how
    /// many of them were taken.
    pub(crate) off: u32,
    pub(crate) len: u32,
    pub(crate) sent: u32,
}

impl Part {
    pub(crate) const EMPTY: Part = Part {
        at: At::Empty,
        block: 0,
        off: 0,
        len: 0,
        sent: 0,
    };
}

/// The bit of `kind` in [`Conn::flying`].
pub(crate) const fn bit(kind: u64) -> u32 {
    1 << kind
}

/// The bits of the sends of a window's pieces.
pub(crate) const PART_BITS: u32 = !((1 << K_PART) - 1);
