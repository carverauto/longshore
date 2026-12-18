// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The receive area in a digest.

use super::Area;
use core::hash::Hasher;
use longshore_common::digest::{Digest, Digester};

/// The area in a digest: the page stacks by what they hold, and where
/// pieces are out by their offsets, not a slot for every byte of the area.
impl Digest for Area {
    fn digest(&self, d: &mut Digester) {
        let Area {
            base,
            refs,
            filling,
            copied,
            pool,
            list,
            back,
            pool_len,
            list_len,
            back_len,
            back_most,
            out,
            out_len,
            at,
            silent,
            starved_until,
            dry_until,
        } = self;
        d.add(&base);
        d.add(&refs);
        d.add(&filling);
        d.add(&copied);
        d.add(&pool[..*pool_len]);
        d.add(&list[..*list_len]);
        d.add(&back[..*back_len]);
        d.add(&back_most);
        d.add(&out_len);
        if *out_len != 0 {
            for (i, &len) in out.iter().enumerate() {
                if len != 0 {
                    d.write_usize(i);
                    d.write_u16(len);
                }
            }
        }
        d.add(&at);
        d.add(&silent);
        d.add(&starved_until);
        d.add(&dry_until);
    }
}
