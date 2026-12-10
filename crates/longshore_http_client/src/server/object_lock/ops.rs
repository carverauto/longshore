// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! HTTP handlers for bucket Object Lock configuration and object-level
//! `?retention` and `?legal-hold` subresources.

use super::xml::{
    parse_legal_hold, parse_object_lock_configuration, parse_retention, write_legal_hold,
    write_object_lock_configuration, write_retention,
};
use super::ObjectLockConfig;
use crate::server::errors::{
    invalid_argument, invalid_request, S3Error, INVALID_BUCKET_STATE, MALFORMED_XML,
    METHOD_NOT_ALLOWED, MISSING_OBJECT_LOCK_CONFIG, MISSING_OBJECT_LOCK_STATE, NO_SUCH_KEY,
    NO_SUCH_VERSION,
};
use crate::server::{Conn, Server};
use longshore_common::io::Io;

const MISSING_LOCK_CONFIG_MSG: &str = "Bucket is missing Object Lock Configuration";
const MISSING_INTEGRITY_MSG: &str =
    "Content-MD5 or x-amz-checksum- header is required for Object Lock requests";

impl Server {
    /// Answer `GET /?object-lock`.
    pub(in crate::server) fn get_object_lock_config<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let Some(cfg) = self.object_lock else {
            return self.s3_error(io, i, &MISSING_OBJECT_LOCK_CONFIG);
        };
        let Some(n) =
            write_object_lock_configuration(io.buf(self.body_buf(i)), cfg.default_retention)
        else {
            return self.status(io, i, 500, "Internal Server Error", 0, 0, false);
        };
        self.conns[i].reply_xml = true;
        self.status(io, i, 200, "OK", n as u64, n as u32, false);
    }

    /// Answer `PUT /?object-lock`.
    pub(in crate::server) fn put_object_lock_config<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        c: &Conn,
        apply_then_close: bool,
    ) {
        if !c.has_integrity_header {
            return self.s3_error(io, i, &invalid_request(MISSING_INTEGRITY_MSG));
        }
        if self.refuse_checksum(io, i, c) {
            return;
        }
        let len = c.request_len as usize;
        if !self.sha256_agrees(&c.asked, &io.buf(self.body_buf(i))[..len]) {
            return self.error_document(io, i, 400, "BadDigest");
        }
        if self.versions.is_none() {
            return self.s3_error(io, i, &INVALID_BUCKET_STATE);
        }
        let Ok(default_retention) =
            parse_object_lock_configuration(&io.buf(self.body_buf(i))[..len])
        else {
            return self.s3_error(io, i, &MALFORMED_XML);
        };
        self.object_lock = Some(ObjectLockConfig { default_retention });
        if apply_then_close {
            return self.close(io, i);
        }
        self.status(io, i, 200, "OK", 0, 0, false);
    }

    /// Answer `GET` or `PUT` on `/<key>?retention`.
    pub(in crate::server) fn handle_retention<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        c: &Conn,
        apply_then_close: bool,
    ) {
        if self.object_lock.is_none() {
            return self.s3_error(io, i, &invalid_request(MISSING_LOCK_CONFIG_MSG));
        }
        if &c.method[..c.method_len] == b"PUT" {
            self.put_retention(io, i, c, apply_then_close);
        } else {
            self.get_retention(io, i, c);
        }
    }

    fn get_retention<IO: Io>(&mut self, io: &mut IO, i: usize, c: &Conn) {
        let slot = match self.resolve_lock_target(&c.target[..c.target_len], c.asked.version) {
            Ok(slot) => slot,
            Err(e) => return self.reply_lock_target_error(io, i, &e),
        };
        let lock = self.objects[slot].lock;
        let (Some(mode), Some(until)) = (lock.mode, lock.retain_until) else {
            return self.s3_error(io, i, &MISSING_OBJECT_LOCK_STATE);
        };
        let Some(n) = write_retention(io.buf(self.body_buf(i)), mode, until) else {
            return self.status(io, i, 500, "Internal Server Error", 0, 0, false);
        };
        self.conns[i].reply_xml = true;
        self.status(io, i, 200, "OK", n as u64, n as u32, false);
    }

    fn put_retention<IO: Io>(&mut self, io: &mut IO, i: usize, c: &Conn, apply_then_close: bool) {
        if !c.has_integrity_header {
            return self.s3_error(io, i, &invalid_request(MISSING_INTEGRITY_MSG));
        }
        if self.refuse_checksum(io, i, c) {
            return;
        }
        let len = c.request_len as usize;
        if !self.sha256_agrees(&c.asked, &io.buf(self.body_buf(i))[..len]) {
            return self.error_document(io, i, 400, "BadDigest");
        }
        let slot = match self.resolve_lock_target(&c.target[..c.target_len], c.asked.version) {
            Ok(slot) => slot,
            Err(e) => return self.reply_lock_target_error(io, i, &e),
        };
        let Ok(parsed) = parse_retention(&io.buf(self.body_buf(i))[..len]) else {
            return self.s3_error(io, i, &MALFORMED_XML);
        };
        let now = io.unix_secs();
        if let Some((_, until)) = parsed {
            if until <= now {
                return self.s3_error(
                    io,
                    i,
                    &invalid_argument("The retain until date must be in the future!"),
                );
            }
        }
        if let Err(err) = self.check_retention_mutation(slot, now, c.bypass_governance, parsed) {
            return self.s3_error(io, i, &err);
        }
        let o = &mut self.objects[slot];
        match parsed {
            Some((mode, until)) => {
                o.lock.mode = Some(mode);
                o.lock.retain_until = Some(until);
            }
            None => {
                o.lock.mode = None;
                o.lock.retain_until = None;
            }
        }
        if apply_then_close {
            return self.close(io, i);
        }
        self.status(io, i, 200, "OK", 0, 0, false);
    }

    /// Answer `GET` or `PUT` on `/<key>?legal-hold`.
    pub(in crate::server) fn handle_legal_hold<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        c: &Conn,
        apply_then_close: bool,
    ) {
        if self.object_lock.is_none() {
            return self.s3_error(io, i, &invalid_request(MISSING_LOCK_CONFIG_MSG));
        }
        if &c.method[..c.method_len] == b"PUT" {
            self.put_legal_hold(io, i, c, apply_then_close);
        } else {
            self.get_legal_hold(io, i, c);
        }
    }

    fn get_legal_hold<IO: Io>(&mut self, io: &mut IO, i: usize, c: &Conn) {
        let slot = match self.resolve_lock_target(&c.target[..c.target_len], c.asked.version) {
            Ok(slot) => slot,
            Err(e) => return self.reply_lock_target_error(io, i, &e),
        };
        let Some(hold) = self.objects[slot].lock.legal_hold else {
            return self.s3_error(io, i, &MISSING_OBJECT_LOCK_STATE);
        };
        let Some(n) = write_legal_hold(io.buf(self.body_buf(i)), hold) else {
            return self.status(io, i, 500, "Internal Server Error", 0, 0, false);
        };
        self.conns[i].reply_xml = true;
        self.status(io, i, 200, "OK", n as u64, n as u32, false);
    }

    fn put_legal_hold<IO: Io>(&mut self, io: &mut IO, i: usize, c: &Conn, apply_then_close: bool) {
        if !c.has_integrity_header {
            return self.s3_error(io, i, &invalid_request(MISSING_INTEGRITY_MSG));
        }
        if self.refuse_checksum(io, i, c) {
            return;
        }
        let len = c.request_len as usize;
        if !self.sha256_agrees(&c.asked, &io.buf(self.body_buf(i))[..len]) {
            return self.error_document(io, i, 400, "BadDigest");
        }
        let slot = match self.resolve_lock_target(&c.target[..c.target_len], c.asked.version) {
            Ok(slot) => slot,
            Err(e) => return self.reply_lock_target_error(io, i, &e),
        };
        let Ok(hold) = parse_legal_hold(&io.buf(self.body_buf(i))[..len]) else {
            return self.s3_error(io, i, &MALFORMED_XML);
        };
        self.objects[slot].lock.legal_hold = Some(hold);
        if apply_then_close {
            return self.close(io, i);
        }
        self.status(io, i, 200, "OK", 0, 0, false);
    }

    fn resolve_lock_target(&self, target: &[u8], version: u32) -> Result<usize, S3Error> {
        if version != 0 {
            match self.find_version(target, version) {
                Some(slot) if self.objects[slot].kept.marker => Err(METHOD_NOT_ALLOWED),
                Some(slot) => Ok(slot),
                None if self.find(target).is_some() => Err(NO_SUCH_VERSION),
                None => Err(NO_SUCH_KEY),
            }
        } else {
            match self.find(target) {
                Some(slot) if self.objects[slot].kept.marker => Err(NO_SUCH_KEY),
                Some(slot) => Ok(slot),
                None => Err(NO_SUCH_KEY),
            }
        }
    }

    fn reply_lock_target_error<IO: Io>(&mut self, io: &mut IO, i: usize, err: &S3Error) {
        if err.code == "NoSuchKey" {
            self.no_such_key(io, i);
        } else {
            self.s3_error(io, i, err);
        }
    }
}
