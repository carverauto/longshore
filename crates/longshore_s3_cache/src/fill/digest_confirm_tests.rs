// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A question whether a path is still at a version is in the digest by
//! its kind and its version.

use super::*;

/// [`busy`] fills with the sight in slot 1 a question whether its path
/// is still at `version`.
fn asking(version: Version) -> Fills {
    let (mut f, x) = busy();
    f.slots[1].kind = Kind::Confirm { version };
    assert_eq!(f.audit(&x), Ok(()));
    f
}

#[test]
fn a_question_is_in_the_digest_by_its_kind_and_its_version() {
    let sight = digest_of(&busy().0);
    let (one, other) = (digest_of(&asking(V)), digest_of(&asking(Version(2))));
    assert_ne!(one, sight, "a question in a sight's place");
    assert_ne!(one, other, "its version");
    assert_eq!(digest_of(&asking(V)), one);
    // A question of a version is not a block of it.
    let block = |f: &mut Fills| {
        f.slots[0].kind = Kind::Confirm { version: V };
    };
    assert_ne!(changed(block), sight);
}
