// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! An XML 1.0 document read one token at a time, without allocating: the
//! characters, names and references the specification allows, and the
//! markup a store's answer may hold.

/// Whether `b` is XML 1.0 white space: space, tab, line feed or carriage
/// return.
pub(super) fn is_xml_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// Whether `c` is an XML 1.0 `Char` (production 2).
pub(super) fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

/// Whether `c` may start an XML 1.0 name (production 4).
pub(super) fn is_name_start(c: char) -> bool {
    matches!(c,
        ':' | 'A'..='Z' | '_' | 'a'..='z'
        | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
        | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

/// Whether `c` may continue an XML 1.0 name (production 4a).
pub(super) fn is_name_char(c: char) -> bool {
    is_name_start(c)
        || matches!(c,
            '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

/// The character the reference at the start of `text`, which starts with
/// `&`, stands for, and the reference's length: one of the five entities
/// XML predefines, or a character reference to an XML `Char`.
pub(super) fn reference(text: &[u8]) -> Option<(char, usize)> {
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
pub(super) fn references_valid(text: &[u8]) -> bool {
    let mut at = 0;
    while let Some(amp) = text[at..].iter().position(|b| *b == b'&') {
        match reference(&text[at + amp..]) {
            Some((_, len)) => at += amp + len,
            None => return false,
        }
    }
    true
}

/// One piece of an XML document.
pub(super) enum Tok<'a> {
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
pub(super) struct Scan<'a> {
    doc: &'a str,
    at: usize,
}

impl<'a> Scan<'a> {
    /// A scanner of the whole document `doc`: `None` if after any UTF-8
    /// byte order mark it is not UTF-8 text of XML characters.
    pub(super) fn document(doc: &'a [u8]) -> Option<Scan<'a>> {
        let doc = doc.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(doc);
        let doc = std::str::from_utf8(doc).ok()?;
        doc.chars().all(is_xml_char).then_some(Scan { doc, at: 0 })
    }

    pub(super) fn next(&mut self) -> Option<Tok<'a>> {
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
                self.at == 0 && Self::declaration(&body[name_len..end])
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
    /// declaration: version `1.0`, whose rules this reads by, then
    /// optionally encoding UTF-8, the one the document is read in, then
    /// optionally `standalone` `yes` or `no`, in that order.
    fn declaration(decl: &[u8]) -> bool {
        let Some((version, mut at)) = Self::pseudo(decl, 0, b"version") else {
            return false;
        };
        if version != b"1.0" {
            return false;
        }
        if let Some((encoding, next)) = Self::pseudo(decl, at, b"encoding") {
            if !encoding.eq_ignore_ascii_case(b"UTF-8") {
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
pub(super) fn xml_name_len(text: &str) -> usize {
    let mut chars = text.char_indices();
    if !chars.next().is_some_and(|(_, c)| is_name_start(c)) {
        return 0;
    }
    chars
        .find(|(_, c)| !is_name_char(*c))
        .map_or(text.len(), |(at, _)| at)
}
