// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Sizes of a slot's fixed buffers, and the header names the store reads.

use super::KeyPrefix;
use crate::creds::{FIELD_MAX, TOKEN_MAX};
use crate::multipart::UPLOAD_ID_MAX;
use crate::options::{Options, OPTIONS_BYTES, OPTIONS_MAX, PREFIX_MAX};
use crate::report::VERSION_ID_MAX;

/// Longest key once percent-encoded, with the slash before it (1024 encoded key bytes).
pub const KEY_ENCODED_MAX: usize = 1025;
/// A bucket name's longest length.
pub const BUCKET_MAX: usize = 63;
/// A request path: the bucket when it is addressed there, then the key.
pub(super) const PATH_MAX: usize = 1 + BUCKET_MAX + KEY_ENCODED_MAX;
/// The longest continuation token a listing can be resumed with, once
/// percent-encoded: room for a token that carries a key of the longest
/// length with every byte encoded.
pub const LIST_TOKEN_ENCODED_MAX: usize = 3 * (KEY_ENCODED_MAX - 1);
/// A listing's delimiter once percent-encoded.
pub(super) const LIST_DELIMITER_ENCODED_MAX: usize = 64;
/// A listing's prefix or start key once percent-encoded: a key, or a
/// [`KeyPrefix`], with every byte encoded. A query encodes `/`, which a
/// path keeps, so a key that fits the path takes up to three times its
/// room there.
pub(super) const LIST_VALUE_ENCODED_MAX: usize = if KEY_ENCODED_MAX > KeyPrefix::MAX + 1 {
    3 * (KEY_ENCODED_MAX - 1)
} else {
    3 * KeyPrefix::MAX
};
/// A slot's request target: a path, or a listing's full query with bucket,
/// delimiter, fixed fields, prefix, and continuation token or start-after.
pub(super) const TARGET_MAX: usize = {
    let token = b"continuation-token=&".len() + LIST_TOKEN_ENCODED_MAX;
    let start_after = b"&start-after=".len() + LIST_VALUE_ENCODED_MAX;
    let cursor = if token > start_after {
        token
    } else {
        start_after
    };
    (1 + BUCKET_MAX)
        + b"/?".len()
        + b"delimiter=&".len()
        + LIST_DELIMITER_ENCODED_MAX
        + b"list-type=2&max-keys=65535".len()
        + b"&prefix=".len()
        + LIST_VALUE_ENCODED_MAX
        + cursor
};
const _: () = assert!(TARGET_MAX >= PATH_MAX);
/// The longest query of a request about one part before its upload id: a
/// `GetPart`'s.
pub(super) const PART_QUERY_PREFIX_MAX: usize = b"part=&partNumber=10000&uploadId=".len();
/// Room for a slot's query: [`PART_QUERY_PREFIX_MAX`] and an upload id,
/// `versionId=` and a version id, or an Object Lock subresource plus
/// `&versionId=` and a version id, with every byte percent-encoded.
pub(super) const QUERY_MAX: usize = {
    let multipart = PART_QUERY_PREFIX_MAX + 3 * UPLOAD_ID_MAX;
    let version = b"versionId=".len() + 3 * VERSION_ID_MAX;
    let lock = b"legal-hold&versionId=".len() + 3 * VERSION_ID_MAX;
    let mut max = if multipart > version {
        multipart
    } else {
        version
    };
    if lock > max {
        max = lock;
    }
    max
};
/// A credentials file must be smaller than this and than the HTTP buffer
/// size; a larger one is refused rather than read in part.
pub const CREDENTIALS_FILE_MAX: u32 = 8192;

pub(super) const CHECKSUM_HEADER: &str = "x-amz-checksum-crc64nvme";

/// No options: what a comparison sends.
pub(super) static NO_OPTIONS: Options = Options::new();

/// Room for the names of the headers one request signs, joined by `;`:
/// the client's own, and every option's with its vendor prefix.
pub(super) const SIGNED_NAMES_MAX: usize = 512 + OPTIONS_BYTES + (PREFIX_MAX + 1) * OPTIONS_MAX;

/// Room for an Authorization value: a bearer token, or a SigV4 credential
/// scope with the names of every signed header and the signature.
pub(super) const AUTH_MAX: usize = {
    let sigv4 = 256 + FIELD_MAX + 64 + SIGNED_NAMES_MAX;
    let bearer = 7 + TOKEN_MAX;
    if sigv4 > bearer {
        sigv4
    } else {
        bearer
    }
};
