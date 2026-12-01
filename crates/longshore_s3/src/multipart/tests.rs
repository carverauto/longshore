// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

use super::*;

#[test]
fn identifiers_refuse_what_does_not_fit() {
    assert!(UploadId::new(&[b'a'; UPLOAD_ID_MAX]).is_some());
    assert!(UploadId::new(&[b'a'; UPLOAD_ID_MAX + 1]).is_none());
    assert!(PartTag::new(&[b'a'; PART_TAG_MAX + 1]).is_none());
    assert!(PartTag::new(b"").is_none());
    assert_eq!(PartTag::new(b"\"abc\"").unwrap().as_bytes(), b"\"abc\"");
}

#[test]
fn finds_the_upload_id_in_a_real_response() {
    // The shape Amazon S3 documents for CreateMultipartUpload.
    let doc = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<InitiateMultipartUploadResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Bucket>bucket</Bucket><Key>a/b</Key><UploadId>VXBsb2Fk.IElE_-</UploadId></InitiateMultipartUploadResult>";
    assert_eq!(upload_id_in(doc), Some(&b"VXBsb2Fk.IElE_-"[..]));
    assert_eq!(upload_id_in(b"<UploadId></UploadId>"), None);
    assert_eq!(upload_id_in(b"<UploadId>abc"), None);
    assert_eq!(
        upload_id_in(b"<UploadIdentifier>x</UploadIdentifier>"),
        None
    );
    assert_eq!(upload_id_in(b""), None);
    assert_eq!(error_code_in(doc), None);
}

#[test]
fn recognises_an_error_document() {
    let doc = b"<?xml version=\"1.0\"?><Error><Code>InternalError</Code><Message>We encountered an internal error.</Message></Error>";
    assert_eq!(error_code_in(doc), Some(&b"InternalError"[..]));
    // An error document with no code is still an error.
    assert_eq!(error_code_in(b"<Error></Error>"), Some(&b""[..]));
    let ok = b"<CompleteMultipartUploadResult><Location>l</Location><ETag>\"e-2\"</ETag></CompleteMultipartUploadResult>";
    assert_eq!(error_code_in(ok), None);
}

fn part(number: u32, tag: PartTag) -> Part {
    Part::new(number, tag, None)
}

#[test]
fn writes_parts_in_order_with_quotes_escaped() {
    let a = PartTag::new(b"\"aa\"").unwrap();
    let b = PartTag::new(b"\"b&b\"").unwrap();
    let mut out = [0u8; 512];
    let n = write_manifest(&mut out, &[part(1, a), part(7, b)]).unwrap();
    assert_eq!(
        core::str::from_utf8(&out[..n]).unwrap(),
        "<CompleteMultipartUpload>\
         <Part><PartNumber>1</PartNumber><ETag>&quot;aa&quot;</ETag></Part>\
         <Part><PartNumber>7</PartNumber><ETag>&quot;b&amp;b&quot;</ETag></Part>\
         </CompleteMultipartUpload>"
    );
}

#[test]
fn lists_a_part_checksum_after_its_tag() {
    // The element and its place are those of the CompletedPart in Amazon
    // S3's CompleteMultipartUpload reference; the value is the base64 of the
    // CRC-64/NVME check value of "123456789", 0xae8b14860a799888.
    let t = PartTag::new(b"\"t\"").unwrap();
    let mut out = [0u8; 512];
    let parts = [
        Part {
            checksum: Some(*b"rosUhgp5mIg="),
            ..part(1, t)
        },
        part(2, t),
    ];
    let n = write_manifest(&mut out, &parts).unwrap();
    assert_eq!(
        core::str::from_utf8(&out[..n]).unwrap(),
        "<CompleteMultipartUpload>\
         <Part><PartNumber>1</PartNumber><ETag>&quot;t&quot;</ETag>\
         <ChecksumCRC64NVME>rosUhgp5mIg=</ChecksumCRC64NVME></Part>\
         <Part><PartNumber>2</PartNumber><ETag>&quot;t&quot;</ETag></Part>\
         </CompleteMultipartUpload>"
    );
    assert!(write_manifest(&mut out[..n - 1], &parts).is_none());
}

#[test]
fn refuses_a_manifest_that_a_store_would_refuse_or_that_does_not_fit() {
    let t = PartTag::new(b"\"t\"").unwrap();
    let mut out = [0u8; 512];
    assert!(write_manifest(&mut out, &[part(2, t), part(1, t)]).is_none());
    assert!(write_manifest(&mut out, &[part(1, t), part(1, t)]).is_none());
    assert!(write_manifest(&mut out, &[part(0, t)]).is_none());
    assert!(write_manifest(&mut out, &[part(PART_NUMBER_MAX + 1, t)]).is_none());
    assert!(write_manifest(&mut out, &[part(PART_NUMBER_MAX, t)]).is_some());
    let need = write_manifest(&mut out, &[part(1, t)]).unwrap();
    assert!(write_manifest(&mut out[..need - 1], &[part(1, t)]).is_none());
    assert!(write_manifest(&mut out[..need], &[part(1, t)]).is_some());
}

/// The code [`copy_answer`] reads from an error document, copied out of
/// its buffer.
fn code_of(doc: &[u8]) -> Option<Vec<u8>> {
    match copy_answer(doc, &mut [0; CODE_MAX]) {
        CopyAnswer::Error(code) => Some(code.to_vec()),
        CopyAnswer::Copied | CopyAnswer::Invalid => None,
    }
}

/// Whether [`copy_answer`] reads `doc` as a copy made.
fn is_copy_result(doc: &[u8]) -> bool {
    copy_answer(doc, &mut [0; CODE_MAX]) == CopyAnswer::Copied
}

#[test]
fn reads_an_error_code_only_from_a_root_error_element() {
    let doc = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>NoSuchKey</Code><Message>m</Message></Error>";
    assert_eq!(code_of(doc), Some(b"NoSuchKey".to_vec()));
    assert_eq!(code_of(b"<Error></Error>"), Some(Vec::new()));
    assert_eq!(
        code_of(b"<html><!-- <Error><Code>X</Code></Error> --></html>"),
        None
    );
    assert_eq!(code_of(b"<Error><Code>X</Code>"), None);
    assert_eq!(code_of(b"<Error><Code>X</Code></Error><Error/>"), None);
    assert_eq!(
        code_of(b"<Error><Code>NoSuchKey</Code><Message>x</Wrong></Error>"),
        None
    );
    assert_eq!(
        code_of(b"<Error><Code><!-- diagnostic -->SlowDown</Code></Error>"),
        Some(b"SlowDown".to_vec())
    );
    assert_eq!(
        code_of(b"<Error><Code><?pi x?>NoSuchKey<!-- note --></Code></Error>"),
        Some(b"NoSuchKey".to_vec())
    );
}

#[test]
fn a_copy_result_is_a_closed_root_element() {
    assert!(is_copy_result(
        b"<CopyObjectResult xmlns=\"a/b\"><ETag>&quot;e&quot;</ETag></CopyObjectResult>"
    ));
    assert!(is_copy_result(
        b"\xEF\xBB\xBF<?xml version=\"1.0\"?><!-- c --><CopyObjectResult/>\n"
    ));
    assert!(is_copy_result(
        b"<CopyObjectResult><![CDATA[</CopyObjectResult>]]></CopyObjectResult>"
    ));
    assert!(!is_copy_result(
        b"<CopyObjectResult><ETag>x</ETag><!-- </CopyObjectResult>"
    ));
    assert!(!is_copy_result(b"<html><!-- <CopyObjectResult --></html>"));
    assert!(!is_copy_result(b"<CopyObjectResultX></CopyObjectResultX>"));
    assert!(!is_copy_result(b"OK<CopyObjectResult/>"));
    assert!(!is_copy_result(b""));
    assert!(is_copy_result(
        b"<CopyObjectResult a = 'x' b=\"y/>\" ><ETag>e</ETag ></CopyObjectResult >"
    ));
    assert!(!is_copy_result(b"<CopyObjectResult broken/>"));
    assert!(!is_copy_result(b"<CopyObjectResult a=x/>"));
    assert!(!is_copy_result(b"<CopyObjectResult a=\"x\"b=\"y\"/>"));
    assert!(!is_copy_result(b"<CopyObjectResult a=\"<\"/>"));
    assert!(!is_copy_result(b"<CopyObjectResult<x>/>"));
    assert!(!is_copy_result(b"<CopyObjectResult></CopyObjectResult<>"));
    assert!(!is_copy_result(
        b"<CopyObjectResult><1a></1a></CopyObjectResult>"
    ));
    assert!(!is_copy_result(b"<CopyObjectResult / >"));
    assert!(!is_copy_result(
        b"<CopyObjectResult><ETag>x</Wrong></CopyObjectResult>"
    ));
    assert!(!is_copy_result(
        b"<CopyObjectResult><ETag>x</CopyObjectResult></ETag>"
    ));
    let nested = |n: usize| {
        let mut doc = b"<CopyObjectResult>".to_vec();
        doc.extend(b"<a>".repeat(n));
        doc.extend(b"</a>".repeat(n));
        doc.extend(b"</CopyObjectResult>");
        doc
    };
    assert!(is_copy_result(&nested(15)));
    assert!(!is_copy_result(&nested(16)));
}

#[test]
fn reads_an_error_code_split_by_comments() {
    assert_eq!(
        code_of(b"<Error><Code>Slow<!-- detail -->Down</Code></Error>"),
        Some(b"SlowDown".to_vec())
    );
    assert_eq!(
        code_of(b"<Error><Code>NoSuch<?pi?>K<!-- d -->ey</Code></Error>"),
        Some(b"NoSuchKey".to_vec())
    );
    assert_eq!(
        code_of(b"<Error><Code>No<b/>SuchKey</Code></Error>"),
        Some(Vec::new())
    );
    let long = [
        b"<Error><Code>".as_slice(),
        &[b'A'; CODE_MAX + 1],
        b"</Code></Error>",
    ]
    .concat();
    assert_eq!(code_of(&long), Some(Vec::new()));
}

/// XML 1.0 well-formedness constraints (W3C XML 1.0, sections 2.4, 2.5,
/// 2.7, 2.8 and 3.1) that a copy result and an error document both obey.
#[test]
fn a_document_that_is_not_well_formed_is_neither_result_nor_error() {
    let malformed: [&[u8]; 8] = [
        b"<X a=\"1\" a=\"2\"/>",
        b"<![CDATA[ ]]><X/>",
        b"<X/><![CDATA[ ]]>",
        b"<!-- a -- b --><X/>",
        b"<!-- a ---><X/>",
        b"<X>a ]]> b</X>",
        b" <?xml version=\"1.0\"?><X/>",
        b"<?xml version=\"1.0\"?><X><?xml version=\"1.0\"?></X>",
    ];
    for doc in malformed {
        let result = String::from_utf8_lossy(doc).replace('X', "CopyObjectResult");
        assert!(!is_copy_result(result.as_bytes()), "{result}");
        let error = String::from_utf8_lossy(doc)
            .replace("<X/>", "<Error><Code>SlowDown</Code></Error>")
            .replace("<X>", "<Error><Code>NoSuchKey</Code>")
            .replace("</X>", "</Error>")
            .replace("<X ", "<Error ")
            .replace("\"2\"/>", "\"2\"><Code>NoSuchKey</Code></Error>");
        assert_eq!(code_of(error.as_bytes()), None, "{error}");
    }
    let many: String = (0..17).map(|n| format!(" a{n}=\"\"")).collect();
    assert!(!is_copy_result(
        format!("<CopyObjectResult{many}/>").as_bytes()
    ));
    assert!(is_copy_result(b"<?xml version=\"1.0\"?><CopyObjectResult a=\"1\" b=\"1\"><![CDATA[ ]]></CopyObjectResult>"));
    assert_eq!(
        code_of(b"<Error><Code><![CDATA[No]]>SuchKey</Code></Error>"),
        Some(b"NoSuchKey".to_vec())
    );
}

/// XML 1.0 sections 2.6 and 2.8: an XML declaration names a version, then
/// optionally an encoding and standalone, in that order, under the target
/// `xml` in lower case; any other processing instruction has a target that
/// is not `xml` and white space before its data.
#[test]
fn declarations_and_processing_instructions_follow_the_xml_grammar() {
    let good: [&str; 5] = [
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
        "<?xml version='1.0' standalone='no' ?>",
        "<?pi?>",
        "<?pi data?>",
        "<?xml-stylesheet href=\"a\"?>",
    ];
    let bad: [&str; 12] = [
        "<?xml version=\"1.1\"?>",
        "<?xml?>",
        "<?xml ?>",
        "<?XML version=\"1.0\"?>",
        "<?Xml version=\"1.0\"?>",
        "<?xml encoding=\"UTF-8\" version=\"1.0\"?>",
        "<?xml version=\"1.0\" standalone=\"yes\" encoding=\"UTF-8\"?>",
        "<?xml version=\"2.0\"?>",
        "<?xml version=\"1.0\" version=\"1.0\"?>",
        "<?xml version=\"1.0\" standalone=\"maybe\"?>",
        "<?pi=x?>",
        "<?pi/?>",
    ];
    let documents = |prolog: &str| {
        [
            format!("{prolog}<CopyObjectResult/>"),
            format!("{prolog}<Error><Code>NoSuchKey</Code></Error>"),
            format!("{prolog}<Error><Code>SlowDown</Code></Error>"),
        ]
    };
    for prolog in good {
        let [result, missing, slow] = documents(prolog);
        assert!(is_copy_result(result.as_bytes()), "{result}");
        assert_eq!(
            code_of(missing.as_bytes()),
            Some(b"NoSuchKey".to_vec()),
            "{missing}"
        );
        assert_eq!(
            code_of(slow.as_bytes()),
            Some(b"SlowDown".to_vec()),
            "{slow}"
        );
    }
    for prolog in bad {
        let [result, missing, slow] = documents(prolog);
        assert!(!is_copy_result(result.as_bytes()), "{result}");
        assert_eq!(code_of(missing.as_bytes()), None, "{missing}");
        assert_eq!(code_of(slow.as_bytes()), None, "{slow}");
    }
}

/// XML 1.0 section 2.3: white space is space, tab, line feed and carriage
/// return only; section 2.2: other C0 controls are not characters at all,
/// and a document is UTF-8 here.
#[test]
fn only_xml_white_space_separates_and_no_control_bytes_pass() {
    let ff = |s: &str| s.replace('~', "\x0c");
    let shapes = [
        "<?xml~version=\"1.0\"?>{root}",
        "<?pi~data?>{root}",
        "~{root}",
        "{root}~",
    ];
    let roots = [
        "<CopyObjectResult/>",
        "<Error><Code>NoSuchKey</Code></Error>",
        "<Error><Code>SlowDown</Code></Error>",
    ];
    for shape in shapes {
        let [result, missing, slow] = roots.map(|r| ff(&shape.replace("{root}", r)));
        assert!(!is_copy_result(result.as_bytes()), "{result:?}");
        assert_eq!(code_of(missing.as_bytes()), None, "{missing:?}");
        assert_eq!(code_of(slow.as_bytes()), None, "{slow:?}");
        let [good_result, good_missing, good_slow] =
            roots.map(|r| shape.replace("{root}", r).replace('~', " \t\r\n"));
        assert!(is_copy_result(good_result.as_bytes()), "{good_result:?}");
        assert_eq!(
            code_of(good_missing.as_bytes()),
            Some(b"NoSuchKey".to_vec()),
            "{good_missing:?}"
        );
        assert_eq!(
            code_of(good_slow.as_bytes()),
            Some(b"SlowDown".to_vec()),
            "{good_slow:?}"
        );
    }
    for doc in [
        ff("<CopyObjectResult~/>"),
        ff("<CopyObjectResult a=\"1\"~b=\"2\"/>"),
        ff("<CopyObjectResult></CopyObjectResult~>"),
        ff("<Error~><Code>NoSuchKey</Code></Error>"),
        ff("<Error><Code>NoSuchKey</Code~></Error>"),
    ] {
        assert!(!is_copy_result(doc.as_bytes()), "{doc:?}");
        assert_eq!(code_of(doc.as_bytes()), None, "{doc:?}");
    }
    assert!(!is_copy_result(
        b"<CopyObjectResult>\x00</CopyObjectResult>"
    ));
    assert!(!is_copy_result(
        b"<CopyObjectResult>\x0b</CopyObjectResult>"
    ));
    assert!(!is_copy_result(
        b"<CopyObjectResult>\xff</CopyObjectResult>"
    ));
    assert_eq!(code_of(b"<Error><Code>NoSuchKey\x00</Code></Error>"), None);
    assert!(is_copy_result(
        "<CopyObjectResult>é</CopyObjectResult>".as_bytes()
    ));
}

/// XML 1.0 Fifth Edition: production 2 (Char), productions 4 and 4a
/// (NameStartChar, NameChar), section 4.6 (the five predefined entities)
/// and production 66 (CharRef, whose character must be a Char).
#[test]
fn characters_names_and_references_follow_xml_1_0() {
    let wrap = |inner: &str| {
        [
            format!("<CopyObjectResult><ETag>{inner}</ETag></CopyObjectResult>"),
            format!("<Error><Code>NoSuchKey</Code><Message>{inner}</Message></Error>"),
        ]
    };
    for inner in [
        "&broken;",
        "a & b",
        "&#0;",
        "&#xD800;",
        "&#xFFFE;",
        "&#x110000;",
        "&#99999999999;",
        "&#;",
        "&#x;",
        "\u{FFFE}",
        "\u{FFFF}",
    ] {
        let [result, error] = wrap(inner);
        assert!(!is_copy_result(result.as_bytes()), "{result:?}");
        assert_eq!(code_of(error.as_bytes()), None, "{error:?}");
    }
    for inner in [
        "&amp;&lt;&gt;&quot;&apos;",
        "&#65;&#x42;&#x10FFFF;",
        "<![CDATA[&broken;]]>",
    ] {
        let [result, error] = wrap(inner);
        assert!(is_copy_result(result.as_bytes()), "{result:?}");
        assert_eq!(
            code_of(error.as_bytes()),
            Some(b"NoSuchKey".to_vec()),
            "{error:?}"
        );
    }
    assert!(!is_copy_result(b"<CopyObjectResult a=\"&broken;\"/>"));
    assert_eq!(
        code_of(b"<Error a=\"&#0;\"><Code>NoSuchKey</Code></Error>"),
        None
    );
    assert!(is_copy_result(b"<CopyObjectResult a=\"&amp;&#x41;\"/>"));
    assert!(is_copy_result(
        "<CopyObjectResult><Ètag·x\u{300}>e</Ètag·x\u{300}></CopyObjectResult>".as_bytes()
    ));
    for bad_start in ["·x", "\u{300}x", "-x", "1x", "\u{D7}x"] {
        let doc = format!("<CopyObjectResult><{bad_start}/></CopyObjectResult>");
        assert!(!is_copy_result(doc.as_bytes()), "{doc:?}");
    }
    assert!(!is_copy_result(
        "<CopyObjectResult><a\u{D7}b/></CopyObjectResult>".as_bytes()
    ));
    assert!(!is_copy_result(b"<CopyObjectResult/><?\xC2\xB7pi?>"));
    assert_eq!(
        code_of(b"<Error><Code>NoSuch&#75;ey</Code></Error>"),
        Some(b"NoSuchKey".to_vec())
    );
    assert_eq!(
        code_of(b"<Error><Code>Slow&#x44;own</Code></Error>"),
        Some(b"SlowDown".to_vec())
    );
    assert_eq!(
        code_of(b"<Error><Code><![CDATA[NoSuch&#75;ey]]></Code></Error>"),
        Some(b"NoSuch&#75;ey".to_vec())
    );
}

/// XML 1.0 section 4.3.3: a document's declared encoding must be the one
/// its bytes are in. These bytes are UTF-8, which US-ASCII is a subset of
/// only when every byte is ASCII and there is no UTF-8 byte order mark.
#[test]
fn a_declared_encoding_must_be_the_documents_own() {
    let doc = |prefix: &str, encoding: &str, root: &str| {
        format!("{prefix}<?xml version=\"1.0\" encoding=\"{encoding}\"?>{root}")
    };
    for (prefix, encoding, root, good) in [
        (
            "\u{FEFF}",
            "UTF-16",
            "<Error><Code>NoSuchKey</Code></Error>",
            false,
        ),
        ("", "UTF-16LE", "<CopyObjectResult/>", false),
        ("", "ISO-8859-1", "<CopyObjectResult/>", false),
        (
            "\u{FEFF}",
            "UTF-8",
            "<Error><Code>NoSuchKey</Code></Error>",
            true,
        ),
        ("", "utf-8", "<CopyObjectResult/>", true),
        ("", "US-ASCII", "<CopyObjectResult/>", true),
        ("\u{FEFF}", "US-ASCII", "<CopyObjectResult/>", false),
        (
            "",
            "US-ASCII",
            "<CopyObjectResult>\u{E9}</CopyObjectResult>",
            false,
        ),
    ] {
        let text = doc(prefix, encoding, root);
        assert_ne!(
            copy_answer(text.as_bytes(), &mut [0; CODE_MAX]) == CopyAnswer::Invalid,
            good,
            "{text:?}"
        );
    }
}

#[global_allocator]
static GUARD: longshore_common::io::alloc_guard::Guard = longshore_common::io::alloc_guard::Guard;

/// A document of many short siblings, a copy result or an error, is read in
/// one pass: each name is read alone, not the rest of the document after
/// it, and nothing is allocated.
#[test]
fn many_siblings_are_read_in_linear_time_without_allocating() {
    use longshore_common::io::alloc_guard::sealed;
    let many = |root: &str, first: &str| {
        let mut doc = format!("<{root}>{first}").into_bytes();
        for _ in 0..200_000 {
            doc.extend_from_slice(b"<a/>");
        }
        doc.extend_from_slice(format!("</{root}>").as_bytes());
        doc
    };
    let result = many("CopyObjectResult", "");
    let error = many("Error", "<Code>Slow<!-- d -->&#x44;own</Code>");
    let start = std::time::Instant::now();
    let (copied, slow) = sealed(|| {
        let mut buf = [0; CODE_MAX];
        let copied = copy_answer(&result, &mut buf) == CopyAnswer::Copied;
        let slow = copy_answer(&error, &mut buf) == CopyAnswer::Error(b"SlowDown");
        (copied, slow)
    });
    assert!(copied && slow);
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
}

/// An `Error` has one `Code`. Two, however the first is written, leave the
/// code unknown, so neither a retry nor an absent source can be read from
/// the second.
#[test]
fn an_error_with_two_codes_names_none() {
    for doc in [
        "<Error><Code/><Code>NoSuchKey</Code></Error>",
        "<Error><Code></Code><Code>NoSuchKey</Code></Error>",
        "<Error><Code>SlowDown</Code><Code/></Error>",
    ] {
        assert_eq!(code_of(doc.as_bytes()), None, "{doc}");
    }
    assert_eq!(code_of(b"<Error><Code/></Error>"), Some(Vec::new()));
    assert_eq!(
        code_of(b"<Error><Message><Code>x</Code></Message><Code>NoSuchKey</Code></Error>"),
        Some(b"NoSuchKey".to_vec())
    );
}
