// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The check at rest, shown the books of the modes: the writes counted
//! as changing their objects, and a read relayed without caching whose
//! piece is fetched into its call's chunk.

use super::tests::{cache, slot};
use super::{CALL, CHANGING, PASS};
use crate::cache::Cache;
use crate::conn::{At, Part, Read, State, Want, Write};
use crate::request::Kind;

/// A cache whose connection 0 relays a call of `kind` at the origin.
fn writing(kind: Kind) -> Cache {
    let mut c = cache();
    c.conns[0] = slot(State::Relay, 0, Want::Nothing);
    c.conns[0].write = Write {
        kind,
        counted: true,
        relaying: true,
        ..Write::NONE
    };
    c
}

fn what(c: &Cache) -> Option<&'static str> {
    c.audit().err().map(|b| b.what())
}

#[test]
fn the_writes_counted_as_changing_are_those_at_the_origin() {
    let mut c = writing(Kind::PutObject);
    assert_eq!(what(&c), Some(CHANGING));
    c.changing = 1;
    assert_eq!(what(&c), None);
    // A part changes no object; a listing neither.
    for kind in [Kind::UploadPart { part: 1 }, Kind::ListV2] {
        c.conns[0].write.kind = kind;
        assert_eq!(what(&c), Some(CHANGING), "{kind:?}");
    }
    c.changing = 0;
    assert_eq!(what(&c), None);
}

/// A cache whose connection 0 is a read that waits, relayed without
/// caching if `pass`, its first piece `at`, its call at the origin if
/// `relaying` and holding a chunk if `chunk`.
fn passing(pass: bool, at: At, (relaying, chunk): (bool, bool)) -> Option<&'static str> {
    let mut c = cache();
    c.conns[0] = slot(State::Wait, 0, Want::Nothing);
    c.conns[0].read = Read {
        count: 1,
        placed: 1,
        pass,
        ..Read::NONE
    };
    let chunk = chunk.then(|| c.x.take().unwrap());
    c.conns[0].write = Write {
        kind: Kind::GetObject,
        counted: relaying,
        relaying,
        chunk,
        ..Write::NONE
    };
    c.parts[0] = Part { at, ..Part::EMPTY };
    what(&c)
}

#[test]
fn a_piece_fetched_without_caching_has_its_request_at_the_origin() {
    assert_eq!(passing(true, At::Passing, (true, true)), None);
    assert_eq!(passing(true, At::Due, (true, true)), None, "let go of");
    assert_eq!(passing(true, At::Due, (false, false)), None);
    assert_eq!(passing(true, At::Passing, (false, false)), Some(PASS));
    assert_eq!(passing(true, At::Passing, (true, false)), Some(PASS));
    // A read served from the cache has no call at the origin.
    assert_eq!(passing(false, At::Due, (true, true)), Some(CALL));
    assert_eq!(passing(false, At::Passing, (false, false)), Some(PASS));
}
