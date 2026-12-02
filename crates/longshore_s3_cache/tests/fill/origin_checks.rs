// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a fill relies on of the S3 client and of the origin, each
//! answer received into a memory chunk taken from the store: the block
//! asked for and no other byte, the refusals, and what comes back when
//! an answer is larger than the chunk.

use super::origin::{body, World, ATTEMPTS, BLOCK, OBJECT_MOST, REQUESTS, STORE_AT};
use longshore_common::io::extents::Extent;
use longshore_common::io::{BufId, Io};
use longshore_common::sim::Faults;
use longshore_http_client::client::Error;
use longshore_http_client::server::Behavior;
use longshore_s3::report::{Answer, Cause, ETag, End, Expect, Limit, Report};
use longshore_s3::s3::{Done, Outcome};
use longshore_s3_cache::store::StoreSizes;

const ONCE: Limit = Limit::new(1, None);
const WHOLE: usize = BLOCK as usize;
/// What a chunk is filled with before an answer is received into it.
const UNTOUCHED: u8 = 0xEE;

fn world() -> World {
    World::new(1, Faults::default(), 4)
}

/// A chunk of the store, every byte of it [`UNTOUCHED`].
fn chunk(w: &mut World) -> Extent {
    let chunk = w.store.take(&mut w.x).expect("a free chunk");
    w.io.buf(chunk.buf()).fill(UNTOUCHED);
    chunk
}

fn report(done: &Done) -> Report {
    let Outcome::Report(report) = done.outcome() else {
        panic!("not a report: {done:?}");
    };
    report
}

fn answer(done: &Done) -> Answer {
    let End::Answered(answer) = report(done).end() else {
        panic!("not answered: {done:?}");
    };
    answer
}

/// A GET of the rig's client, which takes it.
fn ask_get(
    w: &mut World,
    token: u64,
    key: &str,
    range: Option<(u64, u64)>,
    expect: &Expect,
    into: BufId,
    limit: Limit,
) {
    let asked = w.origins[0].get(&mut w.io, token, key, range, expect, into, limit);
    asked.expect("a place at the client");
}

/// A HEAD of the rig's client, which takes it.
fn ask_head(w: &mut World, token: u64, key: &str, expect: &Expect, limit: Limit) {
    let asked = w.origins[0].head(&mut w.io, token, key, expect, limit);
    asked.expect("a place at the client");
}

/// The object `etag` names, and no other.
fn only(etag: &[u8]) -> Expect {
    Expect::default().with_etag(Some(ETag::new(etag).expect("an ETag that fits")))
}

/// The range an answer says it carries: its first byte, its last, and
/// the object's size.
fn range_of(a: &Answer) -> (u64, u64, Option<u64>) {
    let range = a.content_range().expect("a Content-Range");
    (range.first(), range.last(), range.size())
}

#[test]
fn a_block_asked_by_range_is_the_chunks_bytes() {
    let mut w = world();
    let bytes = body(1, 3 * WHOLE);
    let etag = w.put("k", &bytes);
    let (into, beside) = (chunk(&mut w), chunk(&mut w));
    let (first, last) = (u64::from(BLOCK), 2 * u64::from(BLOCK) - 1);
    let block = Some((first, last));
    ask_get(&mut w, 1, "k", block, &only(&etag), into.buf(), ONCE);
    let done = w.done();
    let a = answer(&done);
    assert_eq!((done.token(), a.status(), a.body_len()), (1, 206, BLOCK));
    assert_eq!(range_of(&a), (first, last, Some(3 * u64::from(BLOCK))));
    assert_eq!(a.etag().unwrap().as_bytes(), &etag[..]);
    // A range is not checked against the object's checksum.
    assert_eq!(
        (a.verified(), a.crc64(), a.malformed()),
        (None, None, false)
    );
    assert_eq!(w.io.buf(into.buf()), &bytes[WHOLE..2 * WHOLE]);
    assert!(w.io.buf(beside.buf()).iter().all(|b| *b == UNTOUCHED));
    assert!(w.store.release(&mut w.x, into) && w.store.release(&mut w.x, beside));
}

#[test]
fn the_last_block_is_as_long_as_what_is_left() {
    let mut w = world();
    let left = 1000;
    let bytes = body(2, 2 * WHOLE + left);
    let size = bytes.len() as u64;
    let etag = w.put("k", &bytes);
    let into = chunk(&mut w);
    let first = 2 * u64::from(BLOCK);
    // Asked to the object's last byte, and asked a whole block, which
    // the origin cuts at the object's end: the same answer.
    for last in [size - 1, first + u64::from(BLOCK) - 1] {
        let block = Some((first, last));
        ask_get(&mut w, 2, "k", block, &only(&etag), into.buf(), ONCE);
        let a = answer(&w.done());
        assert_eq!((a.status(), a.body_len()), (206, left as u32));
        assert_eq!(a.content_length(), Some(left as u64));
        assert_eq!(range_of(&a), (first, size - 1, Some(size)));
        let got = w.io.buf(into.buf());
        assert_eq!(&got[..left], &bytes[2 * WHOLE..]);
        assert!(got[left..].iter().all(|b| *b == UNTOUCHED));
    }
}

#[test]
fn an_object_put_again_is_refused_under_its_old_etag() {
    let mut w = world();
    let old = w.put("k", &body(3, 2 * WHOLE));
    let new = w.put("k", &body(4, 2 * WHOLE));
    assert_ne!(old, new);
    let into = chunk(&mut w);
    let block = Some((0, u64::from(BLOCK) - 1));
    ask_get(&mut w, 1, "k", block, &only(&old), into.buf(), ONCE);
    let got = answer(&w.done());
    assert_eq!(got.status(), 412);
    assert_eq!((got.content_range(), got.etag()), (None, None));
    refusal_only(&mut w, into.buf(), got.body_len(), "PreconditionFailed");
    ask_head(&mut w, 2, "k", &only(&old), ONCE);
    assert_eq!(answer(&w.done()).status(), 412);
    ask_head(&mut w, 3, "k", &only(&new), ONCE);
    assert_eq!(answer(&w.done()).status(), 200);
}

#[test]
fn a_missing_object_is_a_404_and_an_erased_one_too() {
    let mut w = world();
    let into = chunk(&mut w);
    let etag = w.put("there", &body(5, 100));
    for key in ["absent", "there"] {
        if key == "there" {
            w.erase(key);
        }
        ask_head(&mut w, 1, key, &Expect::default(), ONCE);
        let head = answer(&w.done());
        assert_eq!((head.status(), head.etag()), (404, None));
        // The same when an ETag is asked for: 404, not 412.
        let block = Some((0, u64::from(BLOCK) - 1));
        ask_get(&mut w, 2, key, block, &only(&etag), into.buf(), ONCE);
        let got = answer(&w.done());
        assert_eq!(got.status(), 404);
        refusal_only(&mut w, into.buf(), got.body_len(), "NoSuchKey");
        w.io.buf(into.buf()).fill(UNTOUCHED);
    }
}

/// What landed in `buf`, `len` bytes, is S3's document of the refusal
/// `code`, and no byte of the object follows it.
fn refusal_only(w: &mut World, buf: BufId, len: u32, code: &str) {
    let landed = w.io.buf(buf);
    let doc = String::from_utf8_lossy(&landed[..len as usize]).into_owned();
    assert!(doc.contains(&format!("<Code>{code}</Code>")), "{doc}");
    assert!(landed[len as usize..].iter().all(|b| *b == UNTOUCHED));
}

#[test]
fn a_head_names_the_object_and_its_size() {
    let mut w = world();
    let bytes = body(6, 3 * WHOLE + 17);
    let etag = w.put("k", &bytes);
    ask_head(&mut w, 9, "k", &Expect::default(), ONCE);
    let done = w.done();
    let a = answer(&done);
    assert_eq!((done.token(), a.status(), a.body_len()), (9, 200, 0));
    assert_eq!(a.content_length(), Some(bytes.len() as u64));
    assert_eq!(a.etag().unwrap().as_bytes(), &etag[..]);
    // As the origin sends it: in its quotes.
    assert!(etag.len() > 2 && etag.starts_with(b"\"") && etag.ends_with(b"\""));
    assert_eq!(w.server.object("/k"), Some(&bytes[..]));
}

#[test]
fn a_whole_object_is_checked_against_the_origins_checksum() {
    let mut w = world();
    let bytes = body(7, WHOLE);
    let etag = w.put("k", &bytes);
    let into = chunk(&mut w);
    ask_get(&mut w, 1, "k", None, &only(&etag), into.buf(), ONCE);
    let a = answer(&w.done());
    assert_eq!((a.status(), a.body_len()), (200, BLOCK));
    assert_eq!((a.verified(), a.content_range()), (Some(true), None));
    assert!(a.crc64().is_some());
    assert_eq!(w.io.buf(into.buf()), &bytes[..]);

    // A bit flipped on the way: the answer says so, and with one attempt
    // more the client asks again by itself.
    for (attempts, verified, sent) in [(1, Some(false), 1), (2, Some(true), 2)] {
        w.server.script(Behavior::FlipBit(5));
        let limit = Limit::new(attempts, None);
        ask_get(&mut w, 2, "k", None, &only(&etag), into.buf(), limit);
        let again = report(&w.done());
        let End::Answered(flipped) = again.end() else {
            panic!("{again:?}");
        };
        assert_eq!((flipped.status(), flipped.body_len()), (200, BLOCK));
        assert_eq!((flipped.verified(), again.sent()), (verified, sent));
        assert_eq!(w.io.buf(into.buf()) == &bytes[..], verified == Some(true));
    }
}

/// The client is told no length of the buffer it receives into, only
/// that no body is longer than one block: a longer one is refused, no
/// byte past the chunk is written, and the report says the request was
/// sent and got no answer, with no status.
#[test]
fn an_answer_larger_than_the_chunk_is_refused_and_ends_inside_it() {
    let mut w = world();
    let bytes = body(8, WHOLE + 1);
    let etag = w.put("k", &bytes);
    let (into, beside) = (chunk(&mut w), chunk(&mut w));
    let too_large = End::Unknown(Cause::Transport(Error::BodyTooLarge));
    // The whole object asked for; a range answered with a whole object,
    // which the origin is scripted to do; and the whole object in
    // chunked encoding, which says no length before its bytes.
    let block = Some((0, u64::from(BLOCK) - 1));
    let asked = [
        (None, Behavior::Normal, true),
        (block, Behavior::StatusWithBody(200, BLOCK + 1), true),
        (None, Behavior::ChunkedBody(4096), false),
    ];
    for (range, behavior, unwritten) in asked {
        w.server.script(behavior);
        let limit = Limit::new(ATTEMPTS, None);
        ask_get(&mut w, 1, "k", range, &only(&etag), into.buf(), limit);
        let r = report(&w.done());
        // Not asked again: the object would be no smaller.
        assert_eq!((r.end(), r.sent(), r.unanswered()), (too_large, 1, 1));
        // A length said in the head is refused before a byte is
        // written. A chunked body fills the chunk first, and no more.
        let got = w.io.buf(into.buf());
        assert_eq!(got.iter().all(|b| *b == UNTOUCHED), unwritten);
        assert!(unwritten || got == &bytes[..WHOLE]);
        assert!(w.io.buf(beside.buf()).iter().all(|b| *b == UNTOUCHED));
    }
}

/// A range answered with the whole object, when that fits the chunk, is
/// an answer of status 200 with no range: the bytes are not the block's.
#[test]
fn a_range_answered_with_a_whole_object_is_a_200() {
    let mut w = world();
    let etag = w.put("k", &body(9, WHOLE / 2));
    let into = chunk(&mut w);
    w.server.script(Behavior::StatusWithBody(200, 1000));
    let block = Some((0, u64::from(BLOCK) - 1));
    ask_get(&mut w, 1, "k", block, &only(&etag), into.buf(), ONCE);
    let scripted = answer(&w.done());
    assert_eq!((scripted.status(), scripted.body_len()), (200, 1000));
    assert_eq!(
        (scripted.content_range(), scripted.verified()),
        (None, None)
    );

    // A range that starts at or past the object's end this origin, as
    // Amazon S3, answers 416, with nothing of the object.
    w.io.buf(into.buf()).fill(UNTOUCHED);
    let past = Some((u64::from(BLOCK), 2 * u64::from(BLOCK) - 1));
    ask_get(&mut w, 2, "k", past, &only(&etag), into.buf(), ONCE);
    let refused = answer(&w.done());
    assert_eq!((refused.status(), refused.content_range()), (416, None));
    refusal_only(&mut w, into.buf(), refused.body_len(), "InvalidRange");
}

#[test]
fn the_rig_keeps_what_ends_while_it_stores_and_runs_twelve_at_once() {
    let mut w = World::new(2, Faults::default(), REQUESTS);
    let bytes = body(10, OBJECT_MOST as usize);
    let etag = w.put("large", &bytes);
    // A head in flight while the rig stores another object: it is not
    // lost to the rig's own wait.
    ask_head(&mut w, 40, "large", &only(&etag), ONCE);
    let other = w.put("other", &body(11, 10));
    assert_ne!(other, etag);
    assert_eq!(w.done().token(), 40);
    assert!(w.poll().is_none());

    // Every block of the largest object but four, each into its own
    // chunk, all in flight at once.
    let chunks: Vec<Extent> = (0..REQUESTS).map(|_| chunk(&mut w)).collect();
    for (k, into) in chunks.iter().enumerate() {
        let first = k as u64 * u64::from(BLOCK);
        let range = Some((first, first + u64::from(BLOCK) - 1));
        ask_get(
            &mut w,
            k as u64,
            "large",
            range,
            &only(&etag),
            into.buf(),
            ONCE,
        );
    }
    assert_eq!(w.origins[0].in_progress(), REQUESTS as usize);
    let mut ended = vec![false; chunks.len()];
    for _ in 0..chunks.len() {
        let done = w.done();
        assert_eq!(answer(&done).status(), 206, "{done:?}");
        ended[done.token() as usize] = true;
    }
    assert!(ended.iter().all(|e| *e));
    for (k, into) in chunks.iter().enumerate() {
        assert_eq!(w.io.buf(into.buf()), &bytes[k * WHOLE..(k + 1) * WHOLE]);
    }
}

/// Resets, short sends, partial receives and delays, and no flipped
/// bits: a range comes with no checksum to catch one.
#[test]
fn blocks_come_whole_through_a_network_with_faults() {
    let faults = Faults::NONE
        .with_reset(20_000)
        .with_short_send(200_000)
        .with_partial_recv(200_000)
        .with_delay(200_000);
    let limit = Limit::new(ATTEMPTS, None);
    let (mut answered, mut asked_again) = (0, 0);
    for seed in 0..8 {
        let mut w = World::new(seed, faults, 4);
        let bytes = body(seed as u8, 3 * WHOLE + 5);
        let etag = w.put("k", &bytes);
        let into = chunk(&mut w);
        for (k, block) in bytes.chunks(WHOLE).enumerate() {
            let first = (k * WHOLE) as u64;
            let range = Some((first, first + u64::from(BLOCK) - 1));
            ask_get(&mut w, 1, "k", range, &only(&etag), into.buf(), limit);
            let r = report(&w.done());
            asked_again += r.sent() - 1;
            // Every attempt may be lost; one that is answered is right.
            if let End::Answered(a) = r.end() {
                answered += 1;
                assert_eq!((a.status(), a.body_len() as usize), (206, block.len()));
                assert_eq!(&w.io.buf(into.buf())[..block.len()], block, "seed {seed}");
            }
        }
        w.erase("k");
        assert_eq!(w.server.object("/k"), None);
    }
    assert!(
        answered >= 24 && asked_again > 0,
        "{answered} {asked_again}"
    );
}

/// The store's chunks are the backend's block-aligned buffers, one
/// block each, beside the client's and the origin's.
#[test]
fn the_rig_plans_one_backend_for_the_three() {
    let sizes = StoreSizes::new(3, 2).with_block(BLOCK).with_key_max(8);
    let mut w = World::with_sizes(3, Faults::default(), sizes);
    assert_eq!((w.config.memory(), w.config.block()), (3, BLOCK));
    assert_eq!(w.config.token_base(), STORE_AT);
    let aligned = (w.limits.aligned_buffers(), w.limits.aligned_buffer_size());
    assert_eq!(aligned, (3, BLOCK));
    for _ in 0..3 {
        let held = chunk(&mut w);
        assert!(w.limits.is_aligned_buf(held.buf()));
        assert_eq!(w.io.buf(held.buf()).len(), WHOLE);
    }
    assert!(w.store.take(&mut w.x).is_none());
}

#[test]
fn bodies_differ_by_seed_and_by_block() {
    let (a, b) = (body(1, 4 * WHOLE), body(2, 4 * WHOLE));
    assert_eq!(a, body(1, 4 * WHOLE));
    assert_ne!(a, b);
    assert_ne!(a[..WHOLE], b[..WHOLE]);
    let blocks: Vec<&[u8]> = a.chunks(WHOLE).collect();
    for (k, block) in blocks.iter().enumerate() {
        assert!(blocks[..k].iter().all(|other| other != block));
    }
}
