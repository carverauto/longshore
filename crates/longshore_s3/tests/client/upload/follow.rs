// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A reader following an upload stream part by part with `get_part`, by
//! the upload id the writer hands it: what each read is answered while the
//! upload is in progress, once it is completed, and once it is aborted.

use super::rig::*;
use super::write_all;
use common::BUF;
use longshore_s3::client::{Budget, Client};
use longshore_s3::multipart::UploadId;
use longshore_s3::report::{Answer, End, UploadStatus};

use crate::common;

const SIZE: usize = BUF as usize;

/// Room for the reader's buffer beside the ones the stream holds: its
/// records, the buffer it fills and the one a part gave back.
fn shape() -> Shape {
    Shape {
        buffers: 6,
        ..Shape::new()
    }
}

/// Read part `n` of `upload` of `key`: the answer and the bytes received.
fn read(r: &mut Rig, client: &Client, key: &str, upload: &UploadId, n: u32) -> (Answer, Vec<u8>) {
    let into = r.run(client.buffer());
    let pending = client.get_part(key, upload, n, None, into, Budget::UNLIMITED);
    let (report, back) = r.run(pending);
    let End::Answered(a) = report.expect("a request was sent").end() else {
        panic!("part {n} not answered")
    };
    let bytes = back.as_slice()[..a.body_len() as usize].to_vec();
    (a, bytes)
}

/// Whether `body`, an error document, names `code`.
fn names(body: &[u8], code: &str) -> bool {
    let wanted = format!("<Code>{code}</Code>");
    body.windows(wanted.len()).any(|w| w == wanted.as_bytes())
}

#[test]
fn a_reader_follows_an_upload_stream_part_by_part() {
    let mut r = rig(shape());
    let client = r.client.clone();
    // Two buffers and a little: parts 1 and 2 go out as the bytes after
    // them arrive, and part 3 when the stream finishes.
    let data = pattern(2 * SIZE + 100, 4);
    let up = write_all(&mut r, &client, "followed", &data, SIZE);
    let upload = up.upload_id().expect("the stream began its upload");
    for _ in 0..1000 {
        r.pump();
    }

    let (one, bytes) = read(&mut r, &client, "followed", &upload, 1);
    assert_eq!(one.status(), 200);
    assert_eq!(one.upload_status(), Some(UploadStatus::InProgress));
    assert_eq!(bytes, data[..SIZE]);
    let (early, refusal) = read(&mut r, &client, "followed", &upload, 3);
    assert_eq!(early.status(), 404, "not stored yet");
    assert!(names(&refusal, "NoSuchPart"));

    assert_eq!(r.run(up.finish()), Ok(()));
    let (three, last) = read(&mut r, &client, "followed", &upload, 3);
    assert_eq!(three.status(), 200);
    assert_eq!(three.upload_status(), Some(UploadStatus::Completed));
    assert_eq!(last, data[2 * SIZE..]);
    let (two, middle) = read(&mut r, &client, "followed", &upload, 2);
    assert_eq!(two.upload_status(), Some(UploadStatus::Completed));
    assert_eq!(middle, data[SIZE..2 * SIZE]);
    let (four, past) = read(&mut r, &client, "followed", &upload, 4);
    assert_eq!(four.status(), 404, "past the last part");
    assert!(names(&past, "NoSuchPart"));
}

#[test]
fn a_reader_of_an_aborted_upload_is_told_it_is_gone() {
    let mut r = rig(shape());
    let client = r.client.clone();
    let data = pattern(2 * SIZE + 100, 5);
    let up = write_all(&mut r, &client, "dropped", &data, SIZE);
    let upload = up.upload_id().expect("the stream began its upload");
    for _ in 0..1000 {
        r.pump();
    }
    let (one, _) = read(&mut r, &client, "dropped", &upload, 1);
    assert_eq!(one.upload_status(), Some(UploadStatus::InProgress));
    // Dropping the stream aborts its upload.
    drop(up);
    for _ in 0..1000 {
        r.pump();
    }
    assert_eq!(r.lanes[0].server.uploads_in_progress(), 0);
    let (gone, body) = read(&mut r, &client, "dropped", &upload, 1);
    assert_eq!(gone.status(), 404);
    assert!(names(&body, "NoSuchUpload"));
}
