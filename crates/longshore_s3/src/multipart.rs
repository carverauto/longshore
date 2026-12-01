// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Values and documents of a multipart upload.
//!
//! The caller holds an upload's state: the [`UploadId`] returned when it
//! begins and one [`PartTag`] per part stored, with the checksum the part
//! was sent with. The store keeps no table of open uploads. To finish, the
//! caller writes the list of parts into a registered buffer with
//! [`write_manifest`] and sends it with `S3::multipart_complete`.

/// Longest upload id a store may return.
pub const UPLOAD_ID_MAX: usize = 256;
/// Longest part tag (the `ETag` of a stored part, quotes included).
pub const PART_TAG_MAX: usize = 64;
/// Part numbers run from 1 to this.
pub const PART_NUMBER_MAX: u32 = 10_000;

/// Fixed-capacity bytes: the two identifier types below.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fixed<const N: usize> {
    bytes: [u8; N],
    len: u16,
}

impl<const N: usize> Fixed<N> {
    /// `None` if `bytes` is empty or longer than the type holds. Nothing is cut.
    pub fn new(bytes: &[u8]) -> Option<Fixed<N>> {
        if bytes.is_empty() || bytes.len() > N {
            return None;
        }
        let mut out = [0u8; N];
        out[..bytes.len()].copy_from_slice(bytes);
        Some(Fixed {
            bytes: out,
            len: bytes.len() as u16,
        })
    }

    /// The bytes held.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }
}

impl<const N: usize> core::fmt::Debug for Fixed<N> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?}", String::from_utf8_lossy(self.as_bytes()))
    }
}

/// Names one multipart upload in progress.
pub type UploadId = Fixed<UPLOAD_ID_MAX>;
/// What the store returned for one stored part. Completion sends it back.
pub type PartTag = Fixed<PART_TAG_MAX>;

/// One part as the completion document lists it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Part {
    pub(crate) number: u32,
    pub(crate) tag: PartTag,
    pub(crate) checksum: Option<[u8; 12]>,
}

/// The text of the first `<name>...</name>` element in `doc`.
fn element<'a>(doc: &'a [u8], name: &str) -> Option<&'a [u8]> {
    let name = name.as_bytes();
    let mut at = 0;
    while let Some(open) = doc[at..].iter().position(|b| *b == b'<') {
        let start = at + open + 1;
        let rest = &doc[start..];
        if rest.starts_with(name) && rest.get(name.len()) == Some(&b'>') {
            let text = &rest[name.len() + 1..];
            let end = text.iter().position(|b| *b == b'<')?;
            let close = &text[end..];
            let ok = close.starts_with(b"</")
                && close[2..].starts_with(name)
                && close.get(2 + name.len()) == Some(&b'>');
            return ok.then_some(&text[..end]);
        }
        at = start;
    }
    None
}

/// The upload id in the response to beginning an upload.
pub fn upload_id_in(doc: &[u8]) -> Option<&[u8]> {
    element(doc, "UploadId").filter(|id| !id.is_empty())
}

/// The error code of an error document, if `doc` is one. Stores answer some
/// requests with status 200 and an error document, so a success status alone
/// does not mean success.
pub fn error_code_in(doc: &[u8]) -> Option<&[u8]> {
    let at = doc.windows(6).position(|w| w == b"<Error")?;
    Some(element(&doc[at..], "Code").unwrap_or(b""))
}

/// The longest error code [`copy_answer`] reads.
pub(crate) const CODE_MAX: usize = 64;

/// What Amazon S3's answer to a copy says, read from its XML document.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CopyAnswer<'b> {
    /// The root element is `CopyObjectResult`: the object was copied.
    Copied,
    /// The root element is `Error`, with this code: empty when it names
    /// none, or one that is not plain text of at most [`CODE_MAX`] bytes.
    Error(&'b [u8]),
    /// The document is neither, or is not well-formed XML 1.0, so an
    /// `<Error>` inside a comment or another element is not read as one.
    Invalid,
}

/// Read a copy answer in one pass over `doc`, gathering an error's code
/// into `buf` past any comments within it, its references decoded and
/// CDATA kept as written.
pub(crate) fn copy_answer<'b>(doc: &[u8], buf: &'b mut [u8; CODE_MAX]) -> CopyAnswer<'b> {
    match root_element(doc) {
        Some((b"CopyObjectResult", _)) => CopyAnswer::Copied,
        Some((b"Error", inner)) => CopyAnswer::Error(error_code(inner, buf)),
        _ => CopyAnswer::Invalid,
    }
}

/// The code of the direct `Code` child in `inner`, the content of a
/// well-formed `Error` element.
fn error_code<'b>(inner: &str, buf: &'b mut [u8; CODE_MAX]) -> &'b [u8] {
    let mut scan = Scan {
        doc: inner,
        at: 0,
        us_ascii: false,
    };
    let mut depth = 0u32;
    while let Some(tok) = scan.next() {
        match tok {
            Tok::Open(b"Code", false) if depth == 0 => {
                let mut len = 0;
                loop {
                    match scan.next() {
                        Some(Tok::Other) => {}
                        Some(Tok::Cdata(text)) => {
                            let Some(to) = buf.get_mut(len..len + text.len()) else {
                                return &[];
                            };
                            to.copy_from_slice(text);
                            len += text.len();
                        }
                        Some(Tok::Text(mut text)) => {
                            while let Some(&first) = text.first() {
                                let mut utf8 = [0; 4];
                                let (piece, used): (&[u8], usize) = if first == b'&' {
                                    let Some((c, used)) = reference(text) else {
                                        return &[];
                                    };
                                    (c.encode_utf8(&mut utf8).as_bytes(), used)
                                } else {
                                    let plain =
                                        text.iter().position(|b| *b == b'&').unwrap_or(text.len());
                                    (&text[..plain], plain)
                                };
                                let Some(to) = buf.get_mut(len..len + piece.len()) else {
                                    return &[];
                                };
                                to.copy_from_slice(piece);
                                len += piece.len();
                                text = &text[used..];
                            }
                        }
                        Some(Tok::Close(b"Code")) => return &buf[..len],
                        _ => return &[],
                    }
                }
            }
            Tok::Open(_, false) => depth += 1,
            Tok::Close(_) => depth = depth.saturating_sub(1),
            Tok::Open(_, true) | Tok::Text(_) | Tok::Cdata(_) | Tok::Other => {}
            Tok::Bad => break,
        }
    }
    &[]
}

/// Whether `b` is XML 1.0 white space: space, tab, line feed or carriage
/// return.
fn is_xml_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// Whether `c` is an XML 1.0 `Char` (production 2).
fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

/// Whether `c` may start an XML 1.0 name (production 4).
fn is_name_start(c: char) -> bool {
    matches!(c,
        ':' | 'A'..='Z' | '_' | 'a'..='z'
        | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
        | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

/// Whether `c` may continue an XML 1.0 name (production 4a).
fn is_name_char(c: char) -> bool {
    is_name_start(c)
        || matches!(c,
            '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

/// The character the reference at the start of `text`, which starts with
/// `&`, stands for, and the reference's length: one of the five entities
/// XML predefines, or a character reference to an XML `Char`.
fn reference(text: &[u8]) -> Option<(char, usize)> {
    let end = text.iter().position(|b| *b == b';')?;
    let body = &text[1..end];
    let c = match body {
        b"amp" => '&',
        b"lt" => '<',
        b"gt" => '>',
        b"quot" => '"',
        b"apos" => '\'',
        _ => {
            let (digits, radix) = match body.strip_prefix(b"#x") {
                Some(hex) => (hex, 16),
                None => (body.strip_prefix(b"#")?, 10),
            };
            if digits.is_empty() {
                return None;
            }
            let mut value = 0u32;
            for d in digits {
                let digit = char::from(*d).to_digit(radix)?;
                value = value.checked_mul(radix)?.checked_add(digit)?;
            }
            char::from_u32(value).filter(|c| is_xml_char(*c))?
        }
    };
    Some((c, end + 1))
}

/// Whether every `&` in `text` begins a [`reference`].
fn references_valid(text: &[u8]) -> bool {
    let mut at = 0;
    while let Some(amp) = text[at..].iter().position(|b| *b == b'&') {
        match reference(&text[at + amp..]) {
            Some((_, len)) => at += amp + len,
            None => return false,
        }
    }
    true
}

/// Elements open at once that [`root_element`] follows, the root counted.
const DEPTH_MAX: usize = 16;

/// The name and content of the one root element of the XML document
/// `doc`, which may start with a byte order mark and an XML declaration
/// and have white space, comments and processing instructions around the
/// root. `None` if `doc` is not such a document: text or CDATA outside the
/// root, a second root, an end tag that does not match the element it
/// closes, an element that does not close, elements nested deeper than
/// [`DEPTH_MAX`], markup that is not well formed, a reference to an entity
/// XML does not predefine or to a character it does not allow, bytes that
/// are not UTF-8 or characters XML does not allow, or a declared encoding
/// those bytes are not in.
fn root_element(doc: &[u8]) -> Option<(&[u8], &str)> {
    let (doc, bom) = match doc.strip_prefix(b"\xEF\xBB\xBF") {
        Some(rest) => (rest, true),
        None => (doc, false),
    };
    let doc = std::str::from_utf8(doc).ok()?;
    if !doc.chars().all(is_xml_char) {
        return None;
    }
    let mut scan = Scan {
        doc,
        at: 0,
        us_ascii: !bom && doc.is_ascii(),
    };
    let mut open: [&[u8]; DEPTH_MAX] = [b""; DEPTH_MAX];
    let mut depth = 0usize;
    let mut content_at = 0;
    let mut found = None;
    loop {
        let start = scan.at;
        let Some(tok) = scan.next() else {
            return found.filter(|_| depth == 0);
        };
        match tok {
            Tok::Bad => return None,
            Tok::Other => {}
            Tok::Text(text) if depth == 0 && !text.iter().all(|b| is_xml_ws(*b)) => return None,
            Tok::Cdata(_) if depth == 0 => return None,
            Tok::Text(_) | Tok::Cdata(_) => {}
            Tok::Open(_, _) if depth == 0 && found.is_some() => return None,
            Tok::Open(name, true) if depth == 0 => found = Some((name, &doc[scan.at..scan.at])),
            Tok::Open(_, true) => {}
            Tok::Open(name, false) => {
                *open.get_mut(depth)? = name;
                if depth == 0 {
                    content_at = scan.at;
                }
                depth += 1;
            }
            Tok::Close(name) => {
                depth = depth.checked_sub(1)?;
                if open[depth] != name {
                    return None;
                }
                if depth == 0 {
                    found = Some((name, &doc[content_at..start]));
                }
            }
        }
    }
}

/// One piece of an XML document.
enum Tok<'a> {
    /// An element's start tag: its name, and whether it closes itself.
    Open(&'a [u8], bool),
    /// An element's end tag.
    Close(&'a [u8]),
    /// Character data, as written.
    Text(&'a [u8]),
    /// The content of a CDATA section.
    Cdata(&'a [u8]),
    /// A comment or a processing instruction.
    Other,
    /// Markup that is not well formed, or that a store's response never has.
    Bad,
}

/// Attributes one start tag may have.
const ATTRIBUTES_MAX: usize = 16;

/// Reads `doc` one [`Tok`] at a time from `at`, without allocating.
struct Scan<'a> {
    doc: &'a str,
    at: usize,
    /// Whether a declaration may name US-ASCII: the document is all ASCII
    /// and has no UTF-8 byte order mark.
    us_ascii: bool,
}

impl<'a> Scan<'a> {
    fn next(&mut self) -> Option<Tok<'a>> {
        let text = self.doc.get(self.at..).filter(|r| !r.is_empty())?;
        let rest = text.as_bytes();
        let (tok, len) = if rest[0] != b'<' {
            let len = rest.iter().position(|b| *b == b'<').unwrap_or(rest.len());
            let data = &rest[..len];
            if data.windows(3).any(|w| w == b"]]>") || !references_valid(data) {
                return self.bad();
            }
            (Tok::Text(data), len)
        } else if let Some(body) = rest.strip_prefix(b"<!--") {
            match body.windows(3).position(|w| w == b"-->") {
                Some(end)
                    if !body[..end].windows(2).any(|w| w == b"--")
                        && !body[..end].ends_with(b"-") =>
                {
                    (Tok::Other, 4 + end + 3)
                }
                _ => return self.bad(),
            }
        } else if let Some(body) = rest.strip_prefix(b"<![CDATA[") {
            match body.windows(3).position(|w| w == b"]]>") {
                Some(end) => (Tok::Cdata(&body[..end]), 9 + end + 3),
                None => return self.bad(),
            }
        } else if rest.starts_with(b"<?") {
            let body = &rest[2..];
            let name_len = xml_name_len(&text[2..]);
            let target = &body[..name_len];
            let Some(end) = body.windows(2).position(|w| w == b"?>") else {
                return self.bad();
            };
            let well_formed = if target == b"xml" {
                self.at == 0 && self.declaration(&body[name_len..end])
            } else {
                name_len > 0
                    && !target.eq_ignore_ascii_case(b"xml")
                    && (end == name_len || is_xml_ws(body[name_len]))
            };
            if !well_formed {
                return self.bad();
            }
            (Tok::Other, 2 + end + 2)
        } else if rest.starts_with(b"<!") {
            (Tok::Bad, rest.len())
        } else if let Some(body) = rest.strip_prefix(b"</") {
            let name_len = xml_name_len(&text[2..]);
            if name_len == 0 {
                return self.bad();
            }
            match body[name_len..].iter().position(|b| !is_xml_ws(*b)) {
                Some(gt) if body[name_len + gt] == b'>' => {
                    (Tok::Close(&body[..name_len]), 2 + name_len + gt + 1)
                }
                _ => (Tok::Bad, rest.len()),
            }
        } else {
            let body = &text[1..];
            match Self::start_tag(body) {
                Some((name_len, closes, len)) => {
                    (Tok::Open(&body.as_bytes()[..name_len], closes), 1 + len)
                }
                None => (Tok::Bad, rest.len()),
            }
        };
        self.at += len;
        Some(tok)
    }

    /// Whether `decl`, what follows `<?xml` up to `?>`, is an XML 1.0
    /// declaration: a version `1.` and digits, then optionally an encoding
    /// the document is in (UTF-8, or US-ASCII for a document of ASCII
    /// bytes without a byte order mark), then optionally `standalone` `yes`
    /// or `no`, in that order.
    fn declaration(&self, decl: &[u8]) -> bool {
        let Some((version, mut at)) = Self::pseudo(decl, 0, b"version") else {
            return false;
        };
        let digits = version.strip_prefix(b"1.").unwrap_or_default();
        if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
            return false;
        }
        if let Some((encoding, next)) = Self::pseudo(decl, at, b"encoding") {
            let matches_bytes = encoding.eq_ignore_ascii_case(b"UTF-8")
                || (self.us_ascii && encoding.eq_ignore_ascii_case(b"US-ASCII"));
            if !matches_bytes {
                return false;
            }
            at = next;
        }
        if let Some((standalone, next)) = Self::pseudo(decl, at, b"standalone") {
            if standalone != b"yes" && standalone != b"no" {
                return false;
            }
            at = next;
        }
        decl[at..].iter().all(|b| is_xml_ws(*b))
    }

    /// The value of the pseudo-attribute `name` at `at` in a declaration,
    /// after white space, and where it ends.
    fn pseudo<'d>(decl: &'d [u8], at: usize, name: &[u8]) -> Option<(&'d [u8], usize)> {
        let skip = |mut i: usize| {
            while decl.get(i).is_some_and(|b| is_xml_ws(*b)) {
                i += 1;
            }
            i
        };
        let i = skip(at);
        if i == at || !decl[i..].starts_with(name) {
            return None;
        }
        let i = skip(i + name.len());
        if decl.get(i) != Some(&b'=') {
            return None;
        }
        let i = skip(i + 1);
        let quote = *decl.get(i).filter(|q| matches!(q, b'"' | b'\''))?;
        let end = decl[i + 1..].iter().position(|b| *b == quote)?;
        Some((&decl[i + 1..i + 1 + end], i + 1 + end + 1))
    }

    /// The rest of the document is not read.
    fn bad(&mut self) -> Option<Tok<'a>> {
        self.at = self.doc.len();
        Some(Tok::Bad)
    }

    /// A start tag after its `<`: the length of its name, whether it closes
    /// itself, and its length through `>`. Between the name and the end
    /// there may only be attributes, each after white space, written
    /// `name = "value"` or with single quotes, no `<` in a value, and no
    /// name twice: at most [`ATTRIBUTES_MAX`] of them.
    fn start_tag(text: &str) -> Option<(usize, bool, usize)> {
        let body = text.as_bytes();
        let skip = |mut i: usize| {
            while body.get(i).is_some_and(|b| is_xml_ws(*b)) {
                i += 1;
            }
            i
        };
        let name_len = xml_name_len(text);
        if name_len == 0 {
            return None;
        }
        let mut names: [&[u8]; ATTRIBUTES_MAX] = [b""; ATTRIBUTES_MAX];
        let mut count = 0;
        let mut at = name_len;
        loop {
            let i = skip(at);
            match *body.get(i)? {
                b'>' => return Some((name_len, false, i + 1)),
                b'/' => return (body.get(i + 1) == Some(&b'>')).then_some((name_len, true, i + 2)),
                _ if i == at => return None,
                _ => {}
            }
            let attr_len = xml_name_len(&text[i..]);
            let attr = &body[i..i + attr_len];
            if attr_len == 0 || names[..count].contains(&attr) {
                return None;
            }
            *names.get_mut(count)? = attr;
            count += 1;
            let i = skip(i + attr_len);
            if body.get(i) != Some(&b'=') {
                return None;
            }
            let i = skip(i + 1);
            let quote = *body.get(i).filter(|q| matches!(q, b'"' | b'\''))?;
            let value = &body[i + 1..];
            let end = value.iter().position(|b| *b == quote)?;
            if value[..end].contains(&b'<') || !references_valid(&value[..end]) {
                return None;
            }
            at = i + 1 + end + 1;
        }
    }
}

/// The length of the XML name at the start of `text`: 0 if none starts
/// there. Only the name is read.
fn xml_name_len(text: &str) -> usize {
    let mut chars = text.char_indices();
    if !chars.next().is_some_and(|(_, c)| is_name_start(c)) {
        return 0;
    }
    chars
        .find(|(_, c)| !is_name_char(*c))
        .map_or(text.len(), |(at, _)| at)
}

/// Write the completion document for `parts` into `out` and return its
/// length. Parts must be in ascending part-number order, which is the order
/// the store requires. `None` if they are not, a number is out of range, or
/// `out` is too small.
pub fn write_manifest(out: &mut [u8], parts: &[Part]) -> Option<usize> {
    manifest_from(out, parts.iter().copied())
}

/// [`write_manifest`] for parts read one at a time, so they need not lie
/// in one slice: an upload stream keeps them as records in a lent buffer.
pub(crate) fn manifest_from(out: &mut [u8], parts: impl Iterator<Item = Part>) -> Option<usize> {
    let mut n = 0;
    let mut put = |bytes: &[u8]| -> Option<()> {
        out.get_mut(n..n + bytes.len())?.copy_from_slice(bytes);
        n += bytes.len();
        Some(())
    };
    put(b"<CompleteMultipartUpload>")?;
    let mut previous = 0;
    for part in parts {
        if part.number <= previous || part.number > PART_NUMBER_MAX {
            return None;
        }
        previous = part.number;
        let mut digits = [0u8; 5];
        let mut d = digits.len();
        let mut v = part.number;
        while v > 0 {
            d -= 1;
            digits[d] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        put(b"<Part><PartNumber>")?;
        put(&digits[d..])?;
        put(b"</PartNumber><ETag>")?;
        // A tag is quoted; the quotes are written as entities.
        for b in part.tag.as_bytes() {
            match b {
                b'"' => put(b"&quot;")?,
                b'&' => put(b"&amp;")?,
                b'<' => put(b"&lt;")?,
                b'>' => put(b"&gt;")?,
                _ => put(core::slice::from_ref(b))?,
            }
        }
        put(b"</ETag>")?;
        if let Some(sum) = &part.checksum {
            put(b"<ChecksumCRC64NVME>")?;
            put(sum)?;
            put(b"</ChecksumCRC64NVME>")?;
        }
        put(b"</Part>")?;
    }
    put(b"</CompleteMultipartUpload>")?;
    Some(n)
}

#[cfg(test)]
mod tests;

impl Part {
    /// Part `number` as the store tagged it, with the checksum it was sent with.
    #[inline]
    pub const fn new(number: u32, tag: PartTag, checksum: Option<[u8; 12]>) -> Self {
        Part {
            number,
            tag,
            checksum,
        }
    }

    /// 1 to [`PART_NUMBER_MAX`].
    #[inline]
    pub const fn number(self) -> u32 {
        self.number
    }

    /// What the store returned for the part.
    #[inline]
    pub const fn tag(self) -> PartTag {
        self.tag
    }

    /// The part's CRC-64/NVME in base64, as it was sent with the part
    /// (`longshore_crc::crc64_header_value`). A store that keeps a
    /// checksum for the upload refuses a completion that leaves it out of
    /// any part. `None` for a part sent without one, and always on Google
    /// Cloud Storage, whose part checksums are CRC-32C.
    #[inline]
    pub const fn checksum(self) -> Option<[u8; 12]> {
        self.checksum
    }
}
