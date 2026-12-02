// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The judge, shown answers of every kind.

use super::{answered, block, confirm, sight, Asked, Confirm, Facts, Sight, Verdict};
use longshore_s3::s3::{Fatal, Outcome as Ended};

/// The second block of an object of three, the last one short.
const MIDDLE: Asked = Asked {
    first: 4096,
    len: 4096,
    size: 12_000,
    whole: false,
};

/// The answer that is that block.
const GOOD: Facts = Facts {
    status: 206,
    range: Some((4096, 8191, Some(12_000))),
    length: Some(4096),
    body: 4096,
    verified: None,
    malformed: false,
    same: Some(true),
};

/// An object of one block, asked for whole.
const WHOLE: Asked = Asked {
    first: 0,
    len: 900,
    size: 900,
    whole: true,
};

/// The answer that is that object.
const ALL: Facts = Facts {
    status: 200,
    range: None,
    length: Some(900),
    body: 900,
    verified: Some(true),
    malformed: false,
    same: Some(true),
};

#[test]
fn the_range_asked_of_the_length_asked_is_the_block() {
    assert_eq!(block(&GOOD, &MIDDLE), Verdict::Block);
    // What an answer need not say: the object's size, its own length,
    // its ETag.
    let no_size = Facts {
        range: Some((4096, 8191, None)),
        ..GOOD
    };
    assert_eq!(block(&no_size, &MIDDLE), Verdict::Block);
    let no_length = Facts {
        length: None,
        ..GOOD
    };
    assert_eq!(block(&no_length, &MIDDLE), Verdict::Block);
    let no_etag = Facts { same: None, ..GOOD };
    assert_eq!(block(&no_etag, &MIDDLE), Verdict::Block);
    // The last block is as long as what is left of the object.
    let (last, tail) = (
        Asked {
            first: 8192,
            len: 3808,
            ..MIDDLE
        },
        Facts {
            range: Some((8192, 11_999, Some(12_000))),
            length: Some(3808),
            body: 3808,
            ..GOOD
        },
    );
    assert_eq!(block(&tail, &last), Verdict::Block);
    assert_eq!(block(&GOOD, &last), Verdict::Wrong);
}

#[test]
fn another_range_is_not_the_block() {
    for range in [
        None,
        Some((4095, 8191, Some(12_000))),
        Some((4097, 8191, Some(12_000))),
        Some((4096, 8190, Some(12_000))),
        Some((4096, 8192, Some(12_000))),
        Some((0, 4095, Some(12_000))),
        // The range asked, of an object of another size.
        Some((4096, 8191, Some(12_001))),
    ] {
        let got = Facts { range, ..GOOD };
        assert_eq!(block(&got, &MIDDLE), Verdict::Wrong, "{range:?}");
    }
}

#[test]
fn the_whole_object_for_a_range_is_not_the_block() {
    // Even of an object as long as the block.
    let got = Facts {
        status: 200,
        range: None,
        ..GOOD
    };
    assert_eq!(block(&got, &MIDDLE), Verdict::Wrong);
    let named = Facts {
        status: 200,
        ..GOOD
    };
    assert_eq!(block(&named, &MIDDLE), Verdict::Wrong);
}

#[test]
fn a_body_of_another_length_is_not_the_block() {
    for (body, length) in [
        (4095, Some(4096)),
        (4097, Some(4096)),
        (0, Some(4096)),
        (4096, Some(4095)),
        (4096, Some(4097)),
        (4095, None),
    ] {
        let got = Facts {
            body,
            length,
            ..GOOD
        };
        assert_eq!(block(&got, &MIDDLE), Verdict::Wrong, "{body} of {length:?}");
    }
}

#[test]
fn bytes_the_checksum_does_not_match_are_not_the_block() {
    let bad = Facts {
        verified: Some(false),
        ..ALL
    };
    assert_eq!(block(&bad, &WHOLE), Verdict::Wrong);
    let unchecked = Facts {
        verified: None,
        ..ALL
    };
    assert_eq!(block(&unchecked, &WHOLE), Verdict::Block);
    assert_eq!(block(&ALL, &WHOLE), Verdict::Block);
}

#[test]
fn a_header_that_cannot_be_read_spoils_the_answer() {
    let got = Facts {
        malformed: true,
        ..GOOD
    };
    assert_eq!(block(&got, &MIDDLE), Verdict::Wrong);
    let all = Facts {
        malformed: true,
        ..ALL
    };
    assert_eq!(block(&all, &WHOLE), Verdict::Wrong);
}

#[test]
fn an_object_asked_for_whole_is_answered_whole() {
    assert_eq!(block(&ALL, &WHOLE), Verdict::Block);
    // A range of it, though it be all of it, was not asked for.
    let ranged = Facts {
        status: 206,
        range: Some((0, 899, Some(900))),
        ..ALL
    };
    assert_eq!(block(&ranged, &WHOLE), Verdict::Wrong);
    let short = Facts { body: 899, ..ALL };
    assert_eq!(block(&short, &WHOLE), Verdict::Wrong);
    let longer = Facts {
        length: Some(901),
        ..ALL
    };
    assert_eq!(block(&longer, &WHOLE), Verdict::Wrong);
}

#[test]
fn bytes_of_another_version_are_never_the_block() {
    let other = Facts {
        same: Some(false),
        ..GOOD
    };
    assert_eq!(block(&other, &MIDDLE), Verdict::Changed);
    let all = Facts {
        same: Some(false),
        ..ALL
    };
    assert_eq!(block(&all, &WHOLE), Verdict::Changed);
    // Whatever else is wrong with them.
    let short = Facts {
        body: 1,
        same: Some(false),
        ..GOOD
    };
    assert_eq!(block(&short, &MIDDLE), Verdict::Changed);
}

#[test]
fn a_status_is_what_the_origin_said() {
    let with = |status: u16| Facts {
        status,
        same: Some(false),
        ..GOOD
    };
    assert_eq!(block(&with(412), &MIDDLE), Verdict::Changed);
    assert_eq!(block(&with(404), &MIDDLE), Verdict::Gone);
    for status in [100, 199, 300, 304, 403, 416, 500, 503, 599] {
        assert_eq!(block(&with(status), &MIDDLE), Verdict::Refused(status));
    }
    // A success that is neither the object nor a range of it.
    for status in [201, 204, 205, 207, 299] {
        assert_eq!(block(&with(status), &MIDDLE), Verdict::Wrong, "{status}");
        assert_eq!(block(&with(status), &WHOLE), Verdict::Wrong, "{status}");
    }
}

#[test]
fn a_sight_is_an_object_with_a_length() {
    let head = Facts {
        status: 200,
        range: None,
        length: Some(12_000),
        body: 0,
        verified: None,
        malformed: false,
        same: None,
    };
    assert_eq!(sight(&head), Sight::Object(12_000));
    let empty = Facts {
        length: Some(0),
        ..head
    };
    assert_eq!(sight(&empty), Sight::Object(0));
    let unsized_ = Facts {
        length: None,
        ..head
    };
    assert_eq!(sight(&unsized_), Sight::Wrong);
    let unread = Facts {
        malformed: true,
        ..head
    };
    assert_eq!(sight(&unread), Sight::Wrong);
    let with = |status: u16| Facts { status, ..head };
    assert_eq!(sight(&with(404)), Sight::Gone);
    for status in [201, 204, 206, 299] {
        assert_eq!(sight(&with(status)), Sight::Wrong, "{status}");
    }
    for status in [100, 199, 300, 403, 412, 500, 503] {
        assert_eq!(sight(&with(status)), Sight::Refused(status));
    }
    // A status that is no success is that, sized or not.
    let gone = Facts {
        status: 404,
        length: None,
        malformed: true,
        ..head
    };
    assert_eq!(sight(&gone), Sight::Gone);
}

#[test]
fn a_confirmation_is_not_modified_or_an_object() {
    let head = Facts {
        status: 200,
        range: None,
        length: Some(12_000),
        body: 0,
        verified: None,
        malformed: false,
        same: Some(true),
    };
    // An object, of the ETag named or another: which, the fills read
    // from the answer.
    assert_eq!(confirm(&head), Confirm::Object(12_000));
    let other = Facts {
        same: Some(false),
        ..head
    };
    assert_eq!(confirm(&other), Confirm::Object(12_000));
    // Not modified: with the ETag named, or none; not with another, nor
    // with a header that cannot be read.
    let not_modified = Facts {
        status: 304,
        length: None,
        ..head
    };
    assert_eq!(confirm(&not_modified), Confirm::Unchanged);
    let unnamed = Facts {
        same: None,
        ..not_modified
    };
    assert_eq!(confirm(&unnamed), Confirm::Unchanged);
    for spoiled in [
        Facts {
            same: Some(false),
            ..not_modified
        },
        Facts {
            malformed: true,
            ..not_modified
        },
    ] {
        assert_eq!(confirm(&spoiled), Confirm::Wrong, "{spoiled:?}");
    }
    // The rest as a first sight says it.
    let with = |status: u16| Facts { status, ..head };
    assert_eq!(confirm(&with(404)), Confirm::Gone);
    for status in [201, 204, 206] {
        assert_eq!(confirm(&with(status)), Confirm::Wrong, "{status}");
    }
    for status in [300, 403, 412, 500, 503] {
        assert_eq!(confirm(&with(status)), Confirm::Refused(status));
    }
    let unsized_ = Facts {
        length: None,
        ..head
    };
    assert_eq!(confirm(&unsized_), Confirm::Wrong);
}

#[test]
fn only_a_report_with_an_answer_is_answered() {
    for ended in [
        Ended::Stored,
        Ended::NotFound,
        Ended::Erased,
        Ended::Fetched {
            len: 1,
            verified: true,
        },
        Ended::Fatal(Fatal::RangeIgnored),
    ] {
        assert!(answered(&ended).is_none(), "{ended:?}");
    }
}
