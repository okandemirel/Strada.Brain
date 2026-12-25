//! `src/agents/tools/document-text.test.ts`

#![allow(clippy::unwrap_used)]

use sb_tools::agents::tools::document_text::{extract_document_text, pdf_to_text, rtf_to_text};

/// `deflateSync` of `BT /F1 12 Tf (Saltmarsh Field Notes) Tj ET`, as Node writes it.
const DEFLATED_SALTMARSH: &str = "789c730a51d0773354303452084953d0084ecc29c94d2c2ace5070cb4ccd4951f0cb2f492dd65408c952700d0100ff960c9e";

fn unhex(hex: &str) -> Vec<u8> {
    hex.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

/// A PDF with one content stream.
fn pdf_with(body: &[u8]) -> Vec<u8> {
    [
        b"%PDF-1.4\n1 0 obj\n<< /Length 1 >>\nstream\n".as_slice(),
        body,
        b"\nendstream\nendobj\n%%EOF",
    ]
    .concat()
}

fn pdf(buffer: &[u8]) -> Option<String> {
    pdf_to_text(buffer).unwrap()
}

fn rtf(raw: &str) -> Option<String> {
    rtf_to_text(raw).unwrap()
}

fn extract(path: &str, raw: &[u8]) -> Option<String> {
    extract_document_text(path, raw).unwrap()
}

// ── reading a PDF ─────────────────────────────────────────────────────────────

#[test]
fn returns_the_shown_text() {
    let file = pdf_with(&unhex(DEFLATED_SALTMARSH));
    assert_eq!(pdf(&file).as_deref(), Some("Saltmarsh Field Notes"));
}

#[test]
fn reads_an_uncompressed_stream_too() {
    let file = pdf_with(b"BT (Tide tables) Tj ET");
    assert_eq!(pdf(&file).as_deref(), Some("Tide tables"));
}

#[test]
fn ignores_a_stream_that_shows_no_text() {
    let file = pdf_with(b"(this is not a content stream, it has no operators)");
    assert_eq!(pdf(&file), None);
}

#[test]
fn says_nothing_rather_than_guessing_for_a_scanned_page() {
    assert_eq!(pdf(b"%PDF-1.4\nno streams here\n%%EOF"), None);
}

#[test]
fn unescapes_the_literals_pdf_uses() {
    let file = pdf_with(b"BT (a\\(b\\)c) Tj ET");
    assert_eq!(pdf(&file).as_deref(), Some("a(b)c"));
}

// ── reading an RTF ────────────────────────────────────────────────────────────

#[test]
fn returns_the_body_without_the_control_words() {
    let raw = "{\\rtf1\\ansi\\deff0 Saltmarsh Field Notes\\par Tide tables\\par}";
    assert_eq!(
        rtf(raw).as_deref(),
        Some("Saltmarsh Field Notes\nTide tables")
    );
}

#[test]
fn drops_the_font_table_which_is_not_body_text() {
    let raw = "{\\rtf1{\\fonttbl{\\f0 Helvetica-Light;}}Body text\\par}";
    assert_eq!(rtf(raw).as_deref(), Some("Body text"));
}

#[test]
fn does_not_half_eat_a_longer_control_word_that_starts_the_same_way() {
    let raw = "{\\rtf1\\pardirnatural\\tightenfactor0 Body\\par}";
    assert_eq!(rtf(raw).as_deref(), Some("Body"));
}

#[test]
fn keeps_an_escaped_brace_as_a_brace() {
    assert_eq!(rtf("{\\rtf1 a \\{b\\} c\\par}").as_deref(), Some("a {b} c"));
}

// ── choosing how to read a file ───────────────────────────────────────────────

#[test]
fn leaves_plain_text_exactly_as_it_is() {
    assert_eq!(
        extract("notes.md", b"# Title\nbody").as_deref(),
        Some("# Title\nbody")
    );
}

#[test]
fn refuses_a_document_whose_bytes_are_not_the_container_its_name_claims() {
    assert_eq!(extract("fake.docx", b"just text"), None);
    assert_eq!(extract("fake.pptx", b"just text"), None);
}

#[test]
fn is_case_insensitive_about_the_extension() {
    assert_eq!(extract("GDD.DOCX", b"not a zip"), None);
}

// ── OOXML packages ────────────────────────────────────────────────────────────

fn le16(buffer: &mut [u8], at: usize, value: usize) {
    buffer[at..at + 2].copy_from_slice(&u16::try_from(value).unwrap().to_le_bytes());
}

fn le32(buffer: &mut [u8], at: usize, value: usize) {
    buffer[at..at + 4].copy_from_slice(&u32::try_from(value).unwrap().to_le_bytes());
}

/// A store-only ZIP holding several entries, which is what an OOXML package is.
fn zip_with_entries(entries: &[(&str, &str)]) -> Vec<u8> {
    let (mut locals, mut centrals) = (Vec::new(), Vec::new());
    for (name, contents) in entries {
        #[allow(clippy::disallowed_methods)] // Bytes.
        let (name_length, length) = (name.len(), contents.len());
        let offset = locals.len();
        let mut local = [0u8; 30];
        le32(&mut local, 0, 0x0403_4b50);
        le16(&mut local, 8, 0); // stored
        le32(&mut local, 18, length);
        le32(&mut local, 22, length);
        le16(&mut local, 26, name_length);
        let mut central = [0u8; 46];
        le32(&mut central, 0, 0x0201_4b50);
        le16(&mut central, 10, 0);
        le32(&mut central, 20, length);
        le32(&mut central, 24, length);
        le16(&mut central, 28, name_length);
        le32(&mut central, 42, offset);
        locals.extend_from_slice(&local);
        locals.extend_from_slice(name.as_bytes());
        locals.extend_from_slice(contents.as_bytes());
        centrals.extend_from_slice(&central);
        centrals.extend_from_slice(name.as_bytes());
    }
    let mut end = [0u8; 22];
    le32(&mut end, 0, 0x0605_4b50);
    le16(&mut end, 8, entries.len());
    le16(&mut end, 10, entries.len());
    #[allow(clippy::disallowed_methods)] // Bytes.
    let (directory, start) = (centrals.len(), locals.len());
    le32(&mut end, 12, directory);
    le32(&mut end, 16, start);
    [locals, centrals, end.to_vec()].concat()
}

fn slide_xml(text: &str) -> String {
    format!(
        "<p:sld><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"
    )
}

const RELATIONSHIP: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn relationship(id: &str, kind: &str, target: &str) -> String {
    format!("<Relationship Id=\"{id}\" Type=\"{RELATIONSHIP}/{kind}\" Target=\"{target}\"/>")
}

// ── reading a PowerPoint deck ─────────────────────────────────────────────────

#[test]
fn reads_every_slide_of_a_deck_with_a_gap_in_the_part_numbers() {
    let slides = [
        ("ppt/slides/slide1.xml", slide_xml("Saltmarsh Field Notes")),
        ("ppt/slides/slide2.xml", slide_xml("Bird list")),
        ("ppt/slides/slide4.xml", slide_xml("Tide tables")),
        ("ppt/slides/slide5.xml", slide_xml("Mudflat walks")),
    ];
    let entries: Vec<(&str, &str)> = slides.iter().map(|(n, c)| (*n, c.as_str())).collect();
    let text = extract("GDD.pptx", &zip_with_entries(&entries)).unwrap();
    assert!(text.contains("Saltmarsh Field Notes"));
    assert!(text.contains("Bird list"));
    assert!(text.contains("Tide tables"));
    assert!(text.contains("Mudflat walks"));
}

#[test]
fn orders_slides_the_way_the_presentation_lists_them() {
    let rels = format!(
        "<Relationships>{}{}</Relationships>",
        relationship("rId2", "slide", "slides/slide1.xml"),
        relationship("rId3", "slide", "slides/slide2.xml")
    );
    let deck = zip_with_entries(&[
        (
            "ppt/presentation.xml",
            "<p:presentation><p:sldIdLst><p:sldId id=\"257\" r:id=\"rId3\"/><p:sldId id=\"256\" r:id=\"rId2\"/></p:sldIdLst></p:presentation>",
        ),
        ("ppt/_rels/presentation.xml.rels", &rels),
        ("ppt/slides/slide1.xml", &slide_xml("Second in the deck")),
        ("ppt/slides/slide2.xml", &slide_xml("First in the deck")),
    ]);
    let text = extract("GDD.pptx", &deck).unwrap_or_default();
    let first = text.find("First in the deck");
    let second = text.find("Second in the deck");
    assert!(first.is_some() && first < second, "{text}");
    assert!(text.contains("--- Slide 1 ---\nFirst in the deck"));
}

#[test]
fn does_not_emit_a_part_the_presentation_no_longer_lists() {
    let rels = format!(
        "<Relationships>{}</Relationships>",
        relationship("rId2", "slide", "slides/slide1.xml")
    );
    let deck = zip_with_entries(&[
        (
            "ppt/presentation.xml",
            "<p:presentation><p:sldIdLst><p:sldId id=\"256\" r:id=\"rId2\"/></p:sldIdLst></p:presentation>",
        ),
        ("ppt/_rels/presentation.xml.rels", &rels),
        ("ppt/slides/slide1.xml", &slide_xml("Live slide")),
        ("ppt/slides/slide2.xml", &slide_xml("Orphaned leftover")),
    ]);
    let text = extract("GDD.pptx", &deck).unwrap_or_default();
    assert!(text.contains("Live slide"));
    assert!(!text.contains("Orphaned leftover"));
}

// ── reading an Excel workbook ─────────────────────────────────────────────────

fn cell(at: &str, value: &str, kind: Option<&str>) -> String {
    let kind = kind.map_or(String::new(), |t| format!(" t=\"{t}\""));
    format!("<c r=\"{at}\"{kind}><v>{value}</v></c>")
}

#[test]
fn keeps_the_numbers_and_the_row_they_belong_to() {
    let rels = format!(
        "<Relationships>{}</Relationships>",
        relationship("rId1", "worksheet", "worksheets/sheet1.xml")
    );
    let shared = Some("s");
    let sheet = format!(
        "<worksheet><sheetData><row r=\"1\">{}{}{}</row><row r=\"2\">{}{}{}</row><row r=\"3\">{}{}{}</row></sheetData></worksheet>",
        cell("A1", "0", shared),
        cell("B1", "1", shared),
        cell("C1", "2", shared),
        cell("A2", "3", shared),
        cell("B2", "42", None),
        cell("C2", "2.5", None),
        cell("A3", "4", shared),
        cell("B3", "28", None),
        cell("C3", "2", None),
    );
    let book = zip_with_entries(&[
        (
            "xl/workbook.xml",
            "<workbook><sheets><sheet name=\"Tuning\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>",
        ),
        ("xl/_rels/workbook.xml.rels", &rels),
        (
            "xl/sharedStrings.xml",
            "<sst><si><t>Ability</t></si><si><t>Damage</t></si><si><t>Cooldown</t></si><si><t>Fireball</t></si><si><t>Frostbolt</t></si></sst>",
        ),
        ("xl/worksheets/sheet1.xml", &sheet),
    ]);
    let text = extract("tuning.xlsx", &book).unwrap_or_default();
    assert!(text.contains("--- Sheet 1: Tuning ---"));
    assert!(text.contains("Ability\tDamage\tCooldown"));
    assert!(text.contains("Fireball\t42\t2.5"));
    assert!(text.contains("Frostbolt\t28\t2"));
}

#[test]
fn reads_a_workbook_that_has_no_string_cells_at_all() {
    let sheet = format!(
        "<worksheet><sheetData><row r=\"1\">{}{}</row></sheetData></worksheet>",
        cell("A1", "7", None),
        cell("B1", "9", None)
    );
    let book = zip_with_entries(&[("xl/worksheets/sheet1.xml", &sheet)]);
    let text = extract("numbers.xlsx", &book);
    assert!(text.is_some());
    assert!(text.unwrap().contains("7\t9"));
}

#[test]
fn reads_inline_strings_which_streaming_writers_emit_instead_of_the_shared_table() {
    let sheet = format!(
        "<worksheet><sheetData><row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>Heal</t></is></c>{}</row></sheetData></worksheet>",
        cell("B1", "12.75", None)
    );
    let book = zip_with_entries(&[("xl/worksheets/sheet1.xml", &sheet)]);
    assert!(
        extract("inline.xlsx", &book)
            .unwrap()
            .contains("Heal\t12.75")
    );
}
