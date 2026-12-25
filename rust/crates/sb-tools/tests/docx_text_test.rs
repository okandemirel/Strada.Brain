//! `src/agents/tools/docx-text.test.ts`

#![allow(clippy::unwrap_used)]

use sb_tools::agents::tools::docx_text::{docx_to_text, looks_like_zip, read_zip_entry};

fn unhex(hex: &str) -> Vec<u8> {
    hex.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn le16(buffer: &mut [u8], at: usize, value: usize) {
    buffer[at..at + 2].copy_from_slice(&u16::try_from(value).unwrap().to_le_bytes());
}

fn le32(buffer: &mut [u8], at: usize, value: usize) {
    buffer[at..at + 4].copy_from_slice(&u32::try_from(value).unwrap().to_le_bytes());
}

/// `deflateRawSync` of each contents below, as Node writes it.
fn deflated(contents: &str) -> Vec<u8> {
    unhex(match contents {
        "<w:p><w:t>hi</w:t></w:p>" => "b329b72ab0b329b72ab1cbc8b4d107d120b2c00e00",
        "<w:p><w:r><w:t>Orchard survey notes</w:t></w:r></w:p>" => {
            "b329b72ab0b329b72a02112576fe45c9198945290ac5a54565a9950a79f925a9c536fa2019105904260bec00"
        }
        "<w:p><w:t>First paragraph</w:t></w:p><w:p><w:t>Second paragraph</w:t></w:p>" => {
            "b329b72ab0b329b72ab173cb2c2a2e5128482c4a4c2f4a2cc8b0d107098248b03c5451706a727e5e0a765500"
        }
        "<w:p><w:t>Apple</w:t><w:tab/><w:t>Russet</w:t></w:p>" => {
            "b329b72ab0b329b72ab1732c28c849b5d1073141fcc4247d8878506971716a0954421fa41c00"
        }
        "<w:p><w:t>Rock &amp;lt;tag&amp;gt; roll</w:t></w:p>" => {
            "b329b72ab0b329b72ab10bca4fce56504bcc2db0ce29b12e494c0733d34bac158af273726cf4414a4064811d00"
        }
        "<styles/>" => "b3292ea9cc492dd6b70300",
        "payload" => "2b48acccc94f4c0100",
        other => panic!("no recorded deflate of {other}"),
    })
}

/// A minimal ZIP holding one deflated entry, which is what a .docx is.
#[allow(clippy::disallowed_methods)] // Bytes.
fn zip_with(entry_name: &str, contents: &str) -> Vec<u8> {
    let name = entry_name.as_bytes();
    let data = deflated(contents);

    let mut local = [0u8; 30];
    le32(&mut local, 0, 0x0403_4b50);
    le16(&mut local, 8, 8); // deflate
    le32(&mut local, 18, data.len());
    le32(&mut local, 22, contents.len());
    le16(&mut local, 26, name.len());

    let mut central = [0u8; 46];
    le32(&mut central, 0, 0x0201_4b50);
    le16(&mut central, 10, 8);
    le32(&mut central, 20, data.len());
    le32(&mut central, 24, contents.len());
    le16(&mut central, 28, name.len());
    le32(&mut central, 42, 0); // local header offset

    let central_start = local.len() + name.len() + data.len();
    let mut end = [0u8; 22];
    le32(&mut end, 0, 0x0605_4b50);
    le16(&mut end, 8, 1);
    le16(&mut end, 10, 1);
    le32(&mut end, 12, central.len() + name.len());
    le32(&mut end, 16, central_start);

    [&local[..], name, &data, &central, name, &end].concat()
}

fn doc(body: &str) -> Vec<u8> {
    zip_with("word/document.xml", body)
}

fn text(buffer: &[u8]) -> Option<String> {
    docx_to_text(buffer).unwrap()
}

// ── recognising the container ─────────────────────────────────────────────────

#[test]
fn knows_a_zip_when_it_sees_one() {
    assert!(looks_like_zip(&doc("<w:p><w:t>hi</w:t></w:p>")));
}

#[test]
fn does_not_mistake_plain_text_for_one() {
    assert!(!looks_like_zip(b"# Just markdown"));
}

// ── reading the body out of a Word file ───────────────────────────────────────

#[test]
fn returns_the_words_a_person_wrote() {
    let file = doc("<w:p><w:r><w:t>Orchard survey notes</w:t></w:r></w:p>");
    assert_eq!(text(&file).as_deref(), Some("Orchard survey notes"));
}

#[test]
fn keeps_paragraphs_on_separate_lines() {
    let file = doc("<w:p><w:t>First paragraph</w:t></w:p><w:p><w:t>Second paragraph</w:t></w:p>");
    assert_eq!(
        text(&file).as_deref(),
        Some("First paragraph\nSecond paragraph")
    );
}

#[test]
fn turns_a_tab_into_a_tab_not_into_nothing() {
    let file = doc("<w:p><w:t>Apple</w:t><w:tab/><w:t>Russet</w:t></w:p>");
    assert_eq!(text(&file).as_deref(), Some("Apple\tRusset"));
}

#[test]
fn decodes_entities_without_letting_an_ampersand_re_form_one() {
    let file = doc("<w:p><w:t>Rock &amp;lt;tag&amp;gt; roll</w:t></w:p>");
    assert_eq!(text(&file).as_deref(), Some("Rock &lt;tag&gt; roll"));
}

#[test]
fn reports_nothing_for_an_archive_with_no_document_body() {
    assert_eq!(text(&zip_with("word/styles.xml", "<styles/>")), None);
}

#[test]
fn reports_nothing_rather_than_throwing_on_bytes_that_are_not_a_zip() {
    assert_eq!(text(b"not a zip at all"), None);
}

// ── the zip reader ────────────────────────────────────────────────────────────

#[test]
fn finds_the_entry_it_was_asked_for() {
    let found = read_zip_entry(&zip_with("a/b.txt", "payload"), "a/b.txt").unwrap();
    assert_eq!(found.as_deref(), Some(b"payload".as_slice()));
}

#[test]
fn returns_nothing_for_an_entry_that_is_not_there() {
    let found = read_zip_entry(&zip_with("a/b.txt", "payload"), "word/document.xml").unwrap();
    assert_eq!(found, None);
}
