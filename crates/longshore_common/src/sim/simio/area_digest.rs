// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The receive area in a digest.

use super::Area;

/// The area in a digest: the page stacks by what they hold, and where
/// pieces are out by their offsets, not a slot for every byte of the area.
impl core::hash::Hash for Area {
    fn hash<H: core::hash::Hasher>(&self, h: &mut H) {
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
        base.hash(h);
        refs.hash(h);
        filling.hash(h);
        copied.hash(h);
        pool[..*pool_len].hash(h);
        list[..*list_len].hash(h);
        back[..*back_len].hash(h);
        back_most.hash(h);
        out_len.hash(h);
        if *out_len != 0 {
            for (i, &len) in out.iter().enumerate() {
                if len != 0 {
                    h.write_usize(i);
                    h.write_u16(len);
                }
            }
        }
        at.hash(h);
        silent.hash(h);
        starved_until.hash(h);
        dry_until.hash(h);
    }
}
