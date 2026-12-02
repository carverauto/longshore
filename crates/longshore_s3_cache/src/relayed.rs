// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The origin's answer to a call relayed: what the store keeps or
//! forgets of it, and then the client's answer, which is the origin's.
//!
//! No write is acknowledged that the origin did not acknowledge. A write
//! the origin acknowledged changes its object: the body it was received
//! in becomes the new version's block where it can (`keep`), and the
//! path is forgotten where it cannot. A write the origin refused changed
//! nothing, and is answered with the origin's status and code. A write
//! whose outcome nobody knows (no answer came, or the origin failed)
//! forgets the path, and is answered `503 ServiceUnavailable`, which S3
//! clients retry. All of it is done before the answer goes out.

use crate::cache::Cache;
use crate::conn::{Answer, Doc, State, K_SEND};
use crate::refusal::Refusal;
use crate::reply::{self, Passed, Reply, Said as Passing};
use crate::request::Kind;
use crate::store::Path;
use longshore_common::io::Io;
use longshore_s3::report::End;
use longshore_s3::s3::{Fatal, Outcome, Said};

/// How a relayed call ended, as its client is told.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Judged {
    /// The origin acknowledged it.
    Done,
    /// The origin refused it, with this status.
    Refused(u16),
    /// Nobody knows whether the origin acted on it.
    Unknown,
}

/// How the call `kind` ended with `outcome`.
pub(crate) fn judge(kind: Kind, outcome: &Outcome) -> Judged {
    let fits = match (kind, outcome) {
        (Kind::PutObject | Kind::CopyObject | Kind::ListV2 | Kind::Forward, Outcome::Report(r)) => {
            return match r.end() {
                End::Answered(a) if (200..300).contains(&a.status()) => Judged::Done,
                End::Answered(a) => Judged::Refused(a.status()),
                End::NotSent(_) | End::Unknown(_) => Judged::Unknown,
            };
        }
        (_, Outcome::Fatal(Fatal::Status(status))) => return Judged::Refused(*status),
        // A completion or a copy that failed after the origin had begun
        // to answer: the document's code says how.
        (_, Outcome::Fatal(Fatal::ErrorDocument)) => return Judged::Refused(500),
        (_, Outcome::NotFound) => return Judged::Refused(404),
        (_, Outcome::AlreadyExists { .. }) => return Judged::Refused(412),
        (Kind::UploadPart { .. }, Outcome::PartStored { .. })
        | (Kind::CompleteMultipart, Outcome::Stored)
        | (Kind::AbortMultipart, Outcome::Aborted)
        | (Kind::CreateMultipart, Outcome::Begun { .. })
        | (Kind::DeleteObject, Outcome::Erased)
        | (Kind::CopyObject, Outcome::Copied)
        | (Kind::ListV2, Outcome::Listed { .. }) => true,
        _ => false,
    };
    if fits {
        Judged::Done
    } else {
        Judged::Unknown
    }
}

/// Whether the call `kind` changes the object at its key.
pub(crate) const fn changes(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::PutObject | Kind::DeleteObject | Kind::CopyObject | Kind::CompleteMultipart
    )
}

impl Cache {
    /// The origin ended the call of `i` with `outcome`, its last answer
    /// having said `said`: keep or forget what it changed, and answer.
    pub(crate) fn relayed<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        outcome: &Outcome,
        said: &Said,
    ) {
        let w = self.conns[i].write;
        if let Some(n) = self.writing.get_mut(usize::from(w.origin)) {
            *n -= u32::from(w.counted);
        }
        let c = &mut self.conns[i];
        (c.write.relaying, c.write.counted) = (false, false);
        if matches!(w.kind, Kind::GetObject | Kind::HeadObject) {
            return self.passed(io, i, outcome);
        }
        let judged = judge(w.kind, outcome);
        // A refusal changed nothing; a failure of the origin may have.
        let refused = matches!(judged, Judged::Refused(status) if status < 500);
        if w.changes() {
            self.changing -= 1;
            // What is in flight of the path is of the object before; a
            // write of it at the origin with this one keeps nothing,
            // nor does this one.
            if !refused && self.landed(i, (w.origin, w.key_len)) {
                self.conns[i].write.overlapped = true;
            }
        }
        let known = match judged {
            Judged::Done => self.acted(io, i, outcome, said),
            Judged::Refused(_) | Judged::Unknown => {
                self.not_acted(io, i, judged);
                false
            }
        };
        // The deliberate bug the exploration of `through` must find: a
        // write that changes its key answered with its path not forgotten,
        // where it was not learned anew.
        #[cfg(longshore_mutant = "cache_write_not_forgotten")]
        let known = known || w.changes();
        if w.changes() && !known && !refused {
            let from = i * self.cfg.store.sizes.key_max as usize;
            let key = &self.keys[from..from + w.key_len as usize];
            let _: bool = self.store.forget(&mut self.x, Path::new(w.origin, key));
            self.counts.writes_forgotten += 1;
        }

        if self.conns[i].state == State::Closing {
            self.end_write(i);
            return self.free_if_closed(io, i);
        }
        // A body relayed as it arrives: answered once nothing is received
        // into its chunk, and early, the rest of it not read.
        if !self.stream_ended(io, i) {
            return;
        }
        self.answer_relayed(io, i, (judged, outcome), said);
    }

    /// Answer the call of `i`, which ended `judged` with `outcome`, as
    /// the origin answered it: with the origin's answer whole if it came
    /// whole, and else as the cache understood it.
    pub(crate) fn answer_relayed<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        (judged, outcome): (Judged, &Outcome),
        said: &Said,
    ) {
        let c = self.conns[i];
        let w = c.write;
        // What the cache's own answer names, if it answers with its own.
        let (code, doc_etag) = (said.code(), said.etag());
        let put_etag = if let Outcome::Report(r) = outcome {
            match r.end() {
                End::Answered(a) => a.etag(),
                End::NotSent(_) | End::Unknown(_) => None,
            }
        } else {
            None
        };
        let named = Named {
            code: code.as_ref().map(|named| named.as_bytes()),
            doc_etag: doc_etag.as_ref().map(|e| e.as_bytes()),
            put_etag: put_etag.as_ref().map(|e| e.as_bytes()),
        };
        let listed = match (outcome, judged) {
            (Outcome::Listed { len }, Judged::Done) => Some(*len),
            _ => None,
        };
        let origin = (w.said_status != 0)
            .then(|| self.passing_whole(i, listed))
            .flatten()
            .map(|passing| (self.origin_reply(i), passing));
        let (status, (reply, passing)) = match (judged, origin) {
            (_, Some((reply, passing))) => (w.said_status, (reply, passing)),
            // No answer came, or none whole: the client may try again.
            (Judged::Unknown, None) => {
                return self.refuse(io, i, Refusal::Unavailable, (c.close_after, false));
            }
            (Judged::Refused(_) | Judged::Done, None) => {
                let status = status_of(w.kind, judged);
                match self.passing(i, (judged, outcome)) {
                    Some(passing) => {
                        let reply = self.own_reply(i, status, (judged, outcome), named);
                        (status, (reply, passing))
                    }
                    None => return self.refuse(io, i, Refusal::Internal, (c.close_after, false)),
                }
            }
        };
        let written = self.write_relayed(io, i, &reply, &passing);
        self.send_relayed(io, i, status, written, listed);
    }

    /// Answer the call of `i` with the origin's answer, if it came whole
    /// and is all here. Whether it did.
    pub(crate) fn answer_origin<IO: Io>(&mut self, io: &mut IO, i: usize) -> bool {
        let w = self.conns[i].write;
        let Some(passing) = (w.said_status != 0)
            .then(|| self.passing_whole(i, None))
            .flatten()
        else {
            return false;
        };
        let reply = self.origin_reply(i);
        let written = self.write_relayed(io, i, &reply, &passing);
        self.send_relayed(io, i, w.said_status, written, None);
        true
    }

    /// Write the head of the answer to the call of `i`, `reply` with
    /// `passing`: its length, and whether a document follows it from the
    /// call's chunk; `None` if it does not fit.
    fn write_relayed<IO: Io>(
        &self,
        io: &mut IO,
        i: usize,
        reply: &Reply<'_>,
        passing: &Passing<'_>,
    ) -> Option<(u32, bool)> {
        let close = self.conns[i].close_after;
        let after = matches!(passing.doc, Passed::After(_));
        let len = reply::write_said(io.buf(self.tx(i)), reply, passing, close)?;
        Some((len, after))
    }

    /// Send the answer of `status` to the call of `i`, its head `written`;
    /// a listing's document of `listed` bytes, or a document in the call's
    /// chunk, after it.
    fn send_relayed<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        status: u16,
        written: Option<(u32, bool)>,
        listed: Option<u32>,
    ) {
        let close = self.conns[i].close_after;
        let Some((len, after)) = written else {
            return self.refuse(io, i, Refusal::Internal, (close, false));
        };
        // A listing's document is sent after the head, from its chunk, as
        // is a refusal's that came there.
        if let Some(doc) = listed {
            let write = &mut self.conns[i].write;
            (write.len, write.doc) = (doc, Doc::Chunk);
        } else if !after {
            self.end_write(i);
        }
        let slot = &mut self.conns[i];
        slot.answer = Answer::Relayed(status);
        (slot.state, slot.since) = (State::Answer { off: 0, len }, 0);
        self.submit(io, i, K_SEND);
    }

    /// The origin's answer to the call of `i`, as it came: its status,
    /// and, for one without a body, the length it said.
    fn origin_reply(&self, i: usize) -> Reply<'static> {
        let c = self.conns[i];
        let w = c.write;
        let bodiless = c.read.bodiless || matches!(w.said_status, 204 | 304);
        let length = match w.said_length {
            Some(said) if bodiless => Some(said),
            // A HEAD's, or a 304's, that said none: no body.
            None if bodiless && w.said_status != 204 => Some(0),
            Some(_) | None => None,
        };
        Reply::Origin {
            status: w.said_status,
            length,
        }
    }

    /// The cache's own answer to the call of `i`, answered `status`, for
    /// an origin whose answer did not come whole.
    fn own_reply<'a>(
        &'a self,
        i: usize,
        status: u16,
        (judged, outcome): (Judged, &'a Outcome),
        named: Named<'a>,
    ) -> Reply<'a> {
        let w = self.conns[i].write;
        let from = i * self.cfg.store.sizes.key_max as usize;
        let key = &self.keys[from..from + w.key_len as usize];
        let bucket = self
            .buckets
            .get(usize::from(w.origin))
            .map_or(&[][..], |b| b);
        match (judged, outcome) {
            (Judged::Refused(_), _) => Reply::Refused {
                status,
                code: named.code,
            },
            (_, Outcome::PartStored { tag, .. }) => Reply::Stored(Some(tag.as_bytes())),
            (_, Outcome::Begun { upload }) => Reply::Begun {
                bucket,
                key,
                upload: upload.as_bytes(),
            },
            (_, Outcome::Stored) => Reply::Completed {
                bucket,
                key,
                etag: named.doc_etag,
            },
            (_, Outcome::Copied) => Reply::Copied(named.doc_etag),
            (_, Outcome::Listed { len }) => Reply::Listing(*len),
            (_, Outcome::Erased | Outcome::Aborted) => Reply::NoContent,
            (_, Outcome::Report(_)) => Reply::Stored(named.put_etag),
            (
                _,
                Outcome::AlreadyExists { .. }
                | Outcome::Fetched { .. }
                | Outcome::NotFound
                | Outcome::Stat(_)
                | Outcome::ErasedMany { .. }
                | Outcome::Fatal(_),
            ) => Reply::Stored(None),
        }
    }

    /// What of the origin's answer to the call of `i`, which ended
    /// `judged` with `outcome`, goes with its client's: its lines, and
    /// its document with a refusal and a copy. `None` if its lines did
    /// not come whole, or do not fit.
    fn passing(&self, i: usize, (judged, outcome): (Judged, &Outcome)) -> Option<Passing<'_>> {
        let w = self.conns[i].write;
        let lines = self.said_lines(i)?;
        let passes = matches!(
            (judged, outcome),
            (Judged::Refused(_), _) | (_, Outcome::Copied)
        );
        let doc = match (w.doc, self.said_doc(i)) {
            (Doc::Room(_), Some(doc)) if passes => Passed::Here(doc),
            (Doc::Chunk, _) if passes => Passed::After(w.len),
            _ => Passed::No,
        };
        Some(Passing { lines, doc })
    }

    /// What the origin acknowledged of the call of `i`, which ended with
    /// `outcome`, its last answer having said `said`, is kept: a body
    /// as the new version, a part under its upload, an upload begun, the
    /// objects a listing names. Whether the store knows the path as the
    /// call left it.
    /// What of the origin's answer to the call of `i` goes on whole: its
    /// lines and its document, if they came whole and are kept.
    fn passing_whole(&self, i: usize, listed: Option<u32>) -> Option<Passing<'_>> {
        let w = self.conns[i].write;
        let lines = self.said_lines(i)?;
        // A listing's document is the outcome's, in the call's chunk.
        if let Some(len) = listed {
            return Some(Passing {
                lines,
                doc: Passed::After(len),
            });
        }
        let doc = match (w.doc, self.said_doc(i)) {
            (Doc::Room(_), Some(doc)) => Passed::Here(doc),
            (Doc::Chunk, _) => Passed::After(w.len),
            (Doc::None, _) => Passed::No,
            (Doc::Room(_), None) | (Doc::Lost, _) => return None,
        };
        Some(Passing { lines, doc })
    }

    fn acted<IO: Io>(&mut self, io: &mut IO, i: usize, outcome: &Outcome, said: &Said) -> bool {
        match outcome {
            Outcome::Report(r) if self.conns[i].write.kind == Kind::PutObject => match r.end() {
                End::Answered(a) => self.keep_put(io, i, a.etag().as_ref()),
                End::NotSent(_) | End::Unknown(_) => false,
            },
            // A listing teaches the ETag and size of what it names.
            Outcome::Report(_) if self.conns[i].write.kind == Kind::ListV2 => {
                let w = self.conns[i].write;
                if w.doc == Doc::Chunk {
                    self.learn_listing(io, i, w.len);
                }
                false
            }
            // A call sent on whole keeps nothing: what it changed is
            // forgotten.
            Outcome::Report(_) => false,
            Outcome::PartStored { tag, .. } => {
                self.keep_part(io, i, tag);
                false
            }
            Outcome::Stored => self.complete_upload(io, i, said.etag().as_ref()),
            Outcome::Begun { upload } => {
                self.open_upload(io, i, upload);
                false
            }
            Outcome::Listed { len } => {
                self.learn_listing(io, i, *len);
                false
            }
            Outcome::AlreadyExists { .. }
            | Outcome::Fetched { .. }
            | Outcome::NotFound
            | Outcome::Erased
            | Outcome::Aborted
            | Outcome::Stat(_)
            | Outcome::Copied
            | Outcome::ErasedMany { .. }
            | Outcome::Fatal(_) => false,
        }
    }

    /// The call of `i` was refused, or its outcome is unknown: a
    /// completion's upload is let go of unless the origin refused it
    /// and keeps it.
    fn not_acted<IO: Io>(&mut self, io: &mut IO, i: usize, judged: Judged) {
        let refused = matches!(judged, Judged::Refused(status) if status < 500);
        if self.conns[i].write.kind == Kind::CompleteMultipart && !refused {
            if let Some(id) = self.upload_id(io, i) {
                self.drop_upload(i, &id);
            }
        }
    }
}

/// The status the cache answers a call of `kind` with that ended
/// `judged`, when the origin's own answer did not come whole.
const fn status_of(kind: Kind, judged: Judged) -> u16 {
    match judged {
        Judged::Refused(status) => status,
        Judged::Done if matches!(kind, Kind::DeleteObject | Kind::AbortMultipart) => 204,
        Judged::Done | Judged::Unknown => 200,
    }
}

/// What the cache's own answer to a call names that the origin said.
#[derive(Clone, Copy)]
struct Named<'a> {
    /// The code of the origin's refusal.
    code: Option<&'a [u8]>,
    /// The ETag in the origin's document.
    doc_etag: Option<&'a [u8]>,
    /// The ETag the origin gave a PUT.
    put_etag: Option<&'a [u8]>,
}
