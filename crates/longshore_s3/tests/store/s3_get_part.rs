// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `get_part` against the in-tree HTTP server on one simulated `Io`: parts
//! of an upload in progress and of a completed one, ranges, the refusals a
//! reader of an upload tells apart, a store that does not know the call,
//! damage, short answers and a deadline, with heap allocation forbidden
//! while they run.

#[cfg(test)]
mod common;
use common::parts::*;
use common::*;
use longshore_s3::multipart::UploadId;
use longshore_s3::options::Options;
use longshore_s3::report::{Answer, Cause, End, Limit, Report, UploadStatus};
use longshore_s3::s3::SubmitError;

const ONCE: Limit = Limit::new(1, None);

#[cfg(test)]
fn report(w: &mut World) -> Report {
    match w.last().outcome() {
        Outcome::Report(report) => report,
        other @ (Outcome::Stored
        | Outcome::AlreadyExists { .. }
        | Outcome::Fetched { .. }
        | Outcome::Listed { .. }
        | Outcome::NotFound
        | Outcome::Erased
        | Outcome::Begun { .. }
        | Outcome::PartStored { .. }
        | Outcome::Aborted
        | Outcome::Stat(_)
        | Outcome::Copied
        | Outcome::ErasedMany { .. }
        | Outcome::Fatal(_)) => panic!("not a report: {other:?}"),
    }
}

#[cfg(test)]
fn answer(w: &mut World) -> Answer {
    match report(w).end() {
        End::Answered(answer) => answer,
        other @ (End::NotSent(_) | End::Unknown(_)) => panic!("not answered: {other:?}"),
    }
}

#[cfg(test)]
/// Read part `n` of `upload`, or a range of it, into `RX`, within `limit`.
fn read(
    w: &mut World,
    token: u64,
    upload: &UploadId,
    n: u32,
    range: Option<(u64, u64)>,
    limit: Limit,
) -> Report {
    w.s3.get_part(&mut w.io, token, "big", upload, n, range, RX, limit)
        .unwrap();
    report(w)
}

#[cfg(test)]
fn read_once(w: &mut World, token: u64, upload: &UploadId, n: u32) -> Answer {
    w.s3.get_part(&mut w.io, token, "big", upload, n, None, RX, ONCE)
        .unwrap();
    answer(w)
}

#[cfg(test)]
/// The code of the error document the last answer carried.
fn code(w: &World) -> Vec<u8> {
    w.s3.said()
        .code()
        .map(|c| c.as_bytes().to_vec())
        .unwrap_or_default()
}

#[cfg(test)]
/// A store that keeps CRC-64/NVME checksums, and an upload to "big" with
/// part 2 stored.
fn part_two_stored(seed: u64) -> (World, UploadId) {
    let mut w = world_with(seed, Faults::default(), 3, true);
    let upload = w.begin(1, "big", true);
    w.send_part(2, "big", &upload, 2, TX);
    let _: Done = w.last();
    (w, upload)
}

#[cfg(test)]
/// A store that keeps checksums, and "big" completed from parts 1 to 3.
fn completed(seed: u64) -> (World, UploadId) {
    let mut w = world_with(seed, Faults::default(), 3, true);
    let upload = w.begin(1, "big", true);
    let (len, object) = w.three_parts("big", &upload);
    let crc = longshore_crc::crc64_nvme(&object);
    w.s3.multipart_complete(&mut w.io, 20, "big", &upload, TX, len, Some(crc))
        .unwrap();
    assert_eq!(w.last().outcome(), Outcome::Stored);
    (w, upload)
}

#[test]
fn a_part_of_an_upload_in_progress_is_read_with_its_state() {
    let (mut w, upload) = part_two_stored(1);
    let a = read_once(&mut w, 3, &upload, 2);
    let bytes = part_bytes(2);
    assert_eq!((a.status(), a.body_len()), (200, bytes.len() as u32));
    assert_eq!(&w.io.buf(RX)[..bytes.len()], &bytes[..]);
    assert_eq!(a.upload_status(), Some(UploadStatus::InProgress));
    assert_eq!(a.verified(), Some(true), "a whole part is checked");
    assert!(a.etag().is_some() && !a.malformed());

    // Part 1 is not stored yet: a 404 that names the part, not the upload.
    let missing = read_once(&mut w, 4, &upload, 1);
    assert_eq!((missing.status(), missing.upload_status()), (404, None));
    assert_eq!(code(&w), b"NoSuchPart");
}

#[test]
fn a_part_of_a_completed_upload_and_a_range_of_one_are_read() {
    let (mut w, upload) = completed(2);
    let whole = read_once(&mut w, 21, &upload, 2);
    let two = part_bytes(2);
    assert_eq!((whole.status(), whole.body_len()), (200, two.len() as u32));
    assert_eq!(&w.io.buf(RX)[..two.len()], &two[..]);
    assert_eq!(whole.upload_status(), Some(UploadStatus::Completed));
    // As Amazon S3 gives none once the upload is completed, the in-tree
    // server sends no CRC-64/NVME: unchecked, never wrongly checked.
    assert_eq!(whole.verified(), None);

    let range = read(&mut w, 22, &upload, 1, Some((10, 19)), ONCE);
    let End::Answered(range) = range.end() else {
        panic!("{range:?}")
    };
    let one = part_bytes(1);
    assert_eq!((range.status(), range.body_len()), (206, 10));
    assert_eq!(&w.io.buf(RX)[..10], &one[10..20]);
    let served = range.content_range().expect("a Content-Range");
    let size = one.len() as u64;
    assert_eq!(
        (served.first(), served.last(), served.size()),
        (10, 19, Some(size))
    );
    assert_eq!(range.upload_status(), Some(UploadStatus::Completed));
    assert_eq!(range.verified(), None, "a range is not checked");

    // Past the last part, and past the end of a part.
    let past = read_once(&mut w, 23, &upload, 4);
    assert_eq!(past.status(), 404);
    assert_eq!(code(&w), b"NoSuchPart");
    let beyond = read(&mut w, 24, &upload, 1, Some((size, size + 9)), ONCE);
    assert!(
        matches!(beyond.end(), End::Answered(a) if a.status() == 416),
        "{beyond:?}"
    );
}

#[test]
fn an_upload_that_is_not_there_is_told_from_a_part_that_is_not() {
    let (mut w, _) = part_two_stored(3);
    let unknown = UploadId::new(b"sim-upload-ff").unwrap();
    let a = read_once(&mut w, 3, &unknown, 1);
    assert_eq!(a.status(), 404);
    assert_eq!(code(&w), b"NoSuchUpload");
}

#[test]
fn an_answer_without_the_upload_state_is_reported_without_one() {
    let (mut w, upload) = part_two_stored(4);
    // A store that takes the request for a listing of the parts.
    w.server.script(Behavior::Raw(
        b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\n\r\n<ListParts/>!",
    ));
    let a = read_once(&mut w, 3, &upload, 2);
    assert_eq!((a.status(), a.body_len()), (200, 13));
    assert_eq!(a.upload_status(), None);
}

#[test]
fn an_upload_state_not_known_is_malformed_and_reported_without_one() {
    let (mut w, upload) = part_two_stored(9);
    for value in ["PAUSED", ""] {
        let raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nx-amz-multipart-upload-status: {value}\r\n\r\npart"
        );
        w.server.script(Behavior::Raw(Box::leak(
            raw.into_bytes().into_boxed_slice(),
        )));
        let a = read_once(&mut w, 3, &upload, 2);
        assert_eq!(a.status(), 200, "{value:?}");
        assert!(a.malformed(), "{value:?}");
        assert_eq!(a.upload_status(), None, "{value:?}");
    }
}

#[test]
fn get_part_with_sends_the_callers_headers() {
    let (mut w, upload) = part_two_stored(10);
    // The bucket's owner as the caller expects it: the server weighs it.
    for (token, owner, status) in [(3, "111122223333", 200), (4, "444455556666", 403)] {
        let expected = Options::new()
            .header("x-amz-expected-bucket-owner", owner)
            .unwrap();
        w.s3.get_part_with(
            &mut w.io, token, "big", &upload, 2, None, RX, &expected, ONCE,
        )
        .unwrap();
        assert_eq!(answer(&mut w).status(), status, "{owner}");
    }
    // A condition, which Amazon S3 refuses on a `GetPart`.
    let condition = Options::new().header("if-match", "\"anything\"").unwrap();
    w.s3.get_part_with(&mut w.io, 5, "big", &upload, 2, None, RX, &condition, ONCE)
        .unwrap();
    let refused = answer(&mut w);
    assert_eq!((refused.status(), refused.upload_status()), (400, None));
    assert_eq!(code(&w), b"InvalidArgument");
}

#[test]
fn an_upload_of_another_key_is_no_such_upload() {
    let (mut w, upload) = part_two_stored(11);
    w.s3.get_part(&mut w.io, 3, "other", &upload, 2, None, RX, ONCE)
        .unwrap();
    let a = answer(&mut w);
    assert_eq!((a.status(), a.upload_status()), (404, None));
    assert_eq!(code(&w), b"NoSuchUpload");
}

#[test]
fn a_damaged_part_is_read_again_and_damage_every_time_is_reported() {
    let (mut w, upload) = part_two_stored(5);
    w.server.script(Behavior::FlipBit(7));
    let once = read(&mut w, 3, &upload, 2, None, Limit::new(3, None));
    let End::Answered(mended) = once.end() else {
        panic!("{once:?}")
    };
    assert_eq!(
        (mended.status(), mended.verified(), once.sent()),
        (200, Some(true), 2)
    );
    let len = mended.body_len() as usize;
    assert_eq!(&w.io.buf(RX)[..len], &part_bytes(2)[..]);

    for _ in 0..3 {
        w.server.script(Behavior::FlipBit(7));
    }
    let always = read(&mut w, 4, &upload, 2, None, Limit::new(3, None));
    let End::Answered(damaged) = always.end() else {
        panic!("{always:?}")
    };
    assert_eq!((damaged.verified(), always.sent()), (Some(false), 3));
}

#[test]
fn a_part_cut_short_or_reset_is_read_again_within_the_limit() {
    let (mut w, upload) = part_two_stored(6);
    for (token, behavior) in [
        (3, Behavior::TruncateBody),
        (4, Behavior::CloseBeforeResponse),
    ] {
        w.server.script(behavior);
        let r = read(&mut w, token, &upload, 2, None, Limit::new(2, None));
        let End::Answered(a) = r.end() else {
            panic!("{behavior:?}: {r:?}")
        };
        assert_eq!(
            (a.status(), a.verified()),
            (200, Some(true)),
            "{behavior:?}"
        );
        assert_eq!((r.sent(), r.unanswered()), (2, 1), "{behavior:?}");
    }
}

#[test]
fn a_deadline_ends_a_read_the_store_never_answers() {
    let (mut w, upload) = part_two_stored(7);
    let start = w.io.now_ns();
    w.server.script(Behavior::Stall);
    let r = read(
        &mut w,
        3,
        &upload,
        2,
        None,
        Limit::new(4, Some(start + 300 * MS)),
    );
    assert_eq!(r.end(), End::Unknown(Cause::Deadline));
    assert_eq!((r.sent(), r.unanswered()), (1, 1));
}

#[test]
fn a_bad_part_number_or_range_is_refused_before_sending() {
    let (mut w, upload) = part_two_stored(8);
    let before = w.server.requests();
    for n in [0, 10_001] {
        assert_eq!(
            w.s3.get_part(&mut w.io, 3, "big", &upload, n, None, RX, ONCE),
            Err(SubmitError::BadPart)
        );
    }
    assert_eq!(
        w.s3.get_part(&mut w.io, 4, "big", &upload, 2, Some((5, 3)), RX, ONCE),
        Err(SubmitError::BadRange)
    );
    assert_eq!(w.server.requests(), before);
}
