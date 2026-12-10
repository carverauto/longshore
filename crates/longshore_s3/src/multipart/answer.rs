// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What Amazon S3's answer to a copy says: its XML document read in one
//! pass, without allocating, as a well-formed XML 1.0 document whose root
//! is the result or an error, so that markup inside a comment or another
//! element is never read as either.

// Paths given, so that the module reads the same where a fuzz target
// includes `multipart.rs` by its path.
#[path = "answer/scan.rs"]
mod scan;
pub(crate) use scan::{is_xml_ws, reference, Scan, Tok};

/// The longest error code [`copy_answer`] reads: `s3::CODE_MAX`, which
/// the store holds it to.
pub(crate) const CODE_MAX: usize = 64;
/// The room [`copy_answer`] reads a code or an ETag into: the longer of
/// the two, `report::ETAG_MAX`.
pub(crate) const FIELD_MAX: usize = 258;

/// What Amazon S3's answer to a copy says, read from its XML document.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CopyAnswer<'b> {
    /// The root element is `CopyObjectResult`: the object was copied, and
    /// its direct `ETag` is the copy's: empty when it has none, or one that
    /// is not plain text of at most [`FIELD_MAX`] bytes.
    Copied(&'b [u8]),
    /// The root element is `Error`, with this code: empty when it names
    /// none, or one that is not plain text of at most [`CODE_MAX`] bytes.
    Error(&'b [u8]),
    /// The document is neither, or is not well-formed XML 1.0, so an
    /// `<Error>` inside a comment or another element is not read as one.
    Invalid,
}

/// Elements open at once that [`copy_answer`] follows, the root counted.
const DEPTH_MAX: usize = 16;

/// Read a copy answer in one pass over `doc`, an XML document that may
/// start with a byte order mark and an XML declaration and have white
/// space, comments and processing instructions around its one root. An
/// error's code is gathered into `buf` as the document is read, past any
/// comments within it, its references decoded and CDATA kept as written,
/// and given only once the whole document is read. The answer is
/// [`CopyAnswer::Invalid`] for text or CDATA outside the root, a second
/// root, an end tag that does not match the element it closes, an element
/// that does not close, an `Error` with more than one direct `Code`,
/// elements nested deeper than [`DEPTH_MAX`], markup
/// that is not well formed, a reference to an entity XML does not
/// predefine or to a character it does not allow, bytes that are not UTF-8
/// or characters XML does not allow, or a declared encoding those bytes
/// are not in.
pub(crate) fn copy_answer<'b>(doc: &[u8], buf: &'b mut [u8; FIELD_MAX]) -> CopyAnswer<'b> {
    let Some(mut scan) = Scan::document(doc) else {
        return CopyAnswer::Invalid;
    };
    let mut open: [&[u8]; DEPTH_MAX] = [b""; DEPTH_MAX];
    let mut depth = 0usize;
    let mut root: Option<&[u8]> = None;
    let mut closed = false;
    let mut field: Option<Field> = None;
    while let Some(tok) = scan.next() {
        if let Some(f) = field.as_mut().filter(|f| depth == 2 && !f.done) {
            f.read(buf, &tok);
        }
        if let (Tok::Open(name, closes), 1) = (&tok, depth) {
            let wanted = match root {
                Some(b"Error") => Some((&b"Code"[..], CODE_MAX)),
                Some(b"CopyObjectResult") => Some((&b"ETag"[..], FIELD_MAX)),
                _ => None,
            };
            if let Some((_, most)) = wanted.filter(|(want, _)| want == name) {
                if field.is_some() {
                    return CopyAnswer::Invalid;
                }
                field = Some(Field {
                    len: 0,
                    most,
                    plain: true,
                    done: *closes,
                });
            }
        }
        match tok {
            Tok::Bad => return CopyAnswer::Invalid,
            Tok::Other | Tok::Text(_) | Tok::Cdata(_) | Tok::Open(_, true) if depth > 0 => {}
            Tok::Text(text) if !text.iter().all(|b| is_xml_ws(*b)) => return CopyAnswer::Invalid,
            Tok::Cdata(_) => return CopyAnswer::Invalid,
            Tok::Other | Tok::Text(_) => {}
            Tok::Open(_, _) if root.is_some() && depth == 0 => return CopyAnswer::Invalid,
            Tok::Open(name, true) => (root, closed) = (Some(name), true),
            Tok::Open(name, false) => {
                let Some(slot) = open.get_mut(depth) else {
                    return CopyAnswer::Invalid;
                };
                *slot = name;
                root = root.or(Some(name));
                depth += 1;
            }
            Tok::Close(name) => {
                let Some(up) = depth.checked_sub(1).filter(|up| open[*up] == name) else {
                    return CopyAnswer::Invalid;
                };
                depth = up;
                closed |= depth == 0;
            }
        }
    }
    let value = match field {
        Some(Field {
            len, plain: true, ..
        }) => &buf[..len],
        _ => &[],
    };
    match root {
        Some(_) if !closed || depth != 0 => CopyAnswer::Invalid,
        Some(b"CopyObjectResult") => CopyAnswer::Copied(value),
        Some(b"Error") => CopyAnswer::Error(value),
        _ => CopyAnswer::Invalid,
    }
}

/// The one direct child of the root that is read: an `Error`'s `Code`, or
/// a `CopyObjectResult`'s `ETag`.
struct Field {
    /// Its bytes so far in the buffer.
    len: usize,
    /// The most bytes it may have.
    most: usize,
    /// Whether it is plain text that fits.
    plain: bool,
    /// Whether its end tag has been read.
    done: bool,
}

impl Field {
    /// Take `tok`, read directly inside the element.
    fn read(&mut self, buf: &mut [u8; FIELD_MAX], tok: &Tok<'_>) {
        let room = &mut buf[..self.most];
        match *tok {
            Tok::Text(text) => self.plain = self.plain && decode_into(room, &mut self.len, text),
            Tok::Cdata(text) => self.plain = self.plain && append(room, &mut self.len, text),
            Tok::Open(_, _) => self.plain = false,
            Tok::Close(_) => self.done = true,
            Tok::Other | Tok::Bad => {}
        }
    }
}

/// Add `bytes` to the field in `buf` at `len`: false if they do not fit.
fn append(buf: &mut [u8], len: &mut usize, bytes: &[u8]) -> bool {
    let Some(to) = buf.get_mut(*len..*len + bytes.len()) else {
        return false;
    };
    to.copy_from_slice(bytes);
    *len += bytes.len();
    true
}

/// Add character data to the field in `buf` at `len`, its references
/// decoded: false if it does not fit.
fn decode_into(buf: &mut [u8], len: &mut usize, mut text: &[u8]) -> bool {
    while let Some(&first) = text.first() {
        let mut utf8 = [0; 4];
        let (piece, used): (&[u8], usize) = if first == b'&' {
            let Some((c, used)) = reference(text) else {
                return false;
            };
            (c.encode_utf8(&mut utf8).as_bytes(), used)
        } else {
            let plain = text.iter().position(|b| *b == b'&').unwrap_or(text.len());
            (&text[..plain], plain)
        };
        if !append(buf, len, piece) {
            return false;
        }
        text = &text[used..];
    }
    true
}

#[cfg(test)]
#[path = "answer/tests.rs"]
mod tests;
