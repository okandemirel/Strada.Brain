//! `agents/tools/document-text.ts`: readable text out of the formats people hand over. Each is a
//! ZIP of XML or a stream format simple enough to read. What this cannot do is `None`.

use std::collections::HashMap;

use sb_js::to_lower_case;

use super::docx_text::{
    docx_to_text, list_zip_entries, looks_like_zip, read_zip_entry, regex, replace_all, thrown,
};
use super::zlib::{self, RAW, ZLIB};
use crate::error::Error;

/// Text this extractor produced, or `None` when the bytes are not readable text.
pub type ExtractedText = Option<String>;

/// `text || null`.
fn non_empty(text: String) -> ExtractedText {
    Some(text).filter(|t| !t.is_empty())
}

/// Strip XML markup, turning the tags that mean "new line" into new lines.
fn xml_to_text(xml: &str, line_break_tags: &[&str]) -> Result<String, Error> {
    let mut text = xml.to_owned();
    for tag in line_break_tags {
        let (close, empty) = (format!("</{tag}>"), format!(r"<{tag}\b[^>]*/>"));
        text = replace_all(text, &[(&close, "\n"), (&empty, "\n")])?;
    }
    let text = replace_all(
        text,
        &[
            ("<[^>]+>", ""),
            ("&lt;", "<"),
            ("&gt;", ">"),
            ("&quot;", "\""),
            ("&apos;", "'"),
            ("&amp;", "&"),
            (r"\n{3,}", "\n\n"),
        ],
    )?;
    Ok(sb_js::trim(&text).to_owned())
}

/// One entry of a package, read without letting a corrupt part abort the rest.
fn read_part(buffer: &[u8], entry_name: &str) -> Option<String> {
    let found = read_zip_entry(buffer, entry_name).ok()??;
    Some(String::from_utf8_lossy(&found).into_owned())
}

/// The first group of the first match.
fn capture(source: &str, text: &str) -> Result<Option<String>, Error> {
    let found = regex(source, "u")?.exec(text).map_err(thrown)?;
    Ok(found.and_then(|c| c.groups.into_iter().nth(1).flatten()))
}

/// Every match: the whole text, then each group.
fn matches(source: &str, text: &str) -> Result<Vec<Vec<Option<String>>>, Error> {
    let found = regex(source, "gu")?.match_all(text).map_err(thrown)?;
    Ok(found.into_iter().map(|c| c.groups).collect())
}

fn group(groups: &[Option<String>], index: usize) -> &str {
    groups.get(index).and_then(Option::as_deref).unwrap_or("")
}

/// The number in a part name like `ppt/slides/slide12.xml`, for a fallback sort.
fn part_number(name: &str) -> Result<f64, Error> {
    Ok(capture(r"(\d+)\.xml$", name)?.map_or(0.0, |digits| sb_js::number::to_number(&digits)))
}

struct PackageSpec {
    list_part: &'static str,
    rels_part: &'static str,
    item_tag: &'static str,
    relationship_type: &'static str,
    part_pattern: &'static str,
    base: &'static str,
}

struct Part {
    part: String,
    name: Option<String>,
}

/// The parts of an OOXML package in the order the document lists them; where the list is
/// missing, every part in the directory in numeric order.
fn parts_in_document_order(buffer: &[u8], spec: &PackageSpec) -> Result<Vec<Part>, Error> {
    let mut pattern = regex(spec.part_pattern, "u")?;
    let mut on_disk = Vec::new();
    for entry in list_zip_entries(buffer).unwrap_or_default() {
        if pattern.test(&entry).map_err(thrown)? {
            on_disk.push(entry);
        }
    }

    let list = read_part(buffer, spec.list_part).filter(|t| !t.is_empty());
    let rels = read_part(buffer, spec.rels_part).filter(|t| !t.is_empty());
    if let (Some(list), Some(rels)) = (list, rels) {
        let mut target_by_id = HashMap::new();
        for found in matches(r"<Relationship\b[^>]*>", &rels)? {
            let tag = group(&found, 0);
            let id = capture(r#"\bId="([^"]+)""#, tag)?;
            let kind = capture(r#"\bType="([^"]+)""#, tag)?;
            let target = capture(r#"\bTarget="([^"]+)""#, tag)?;
            let (Some(id), Some(target)) = (id, target) else {
                continue;
            };
            if !kind.is_some_and(|k| k.ends_with(spec.relationship_type)) {
                continue;
            }
            let full = match target.strip_prefix('/') {
                Some(rest) => rest.to_owned(),
                None => format!("{}{target}", spec.base),
            };
            target_by_id.insert(id, full);
        }

        let mut ordered = Vec::new();
        for found in matches(&format!(r"<{}\b[^>]*>", spec.item_tag), &list)? {
            let tag = group(&found, 0);
            let Some(rel_id) = capture(r#"\br:id="([^"]+)""#, tag)? else {
                continue;
            };
            // A target of "/" leaves no name, and no part.
            if let Some(part) = target_by_id.get(&rel_id).filter(|part| !part.is_empty()) {
                ordered.push(Part {
                    part: part.clone(),
                    name: capture(r#"\bname="([^"]+)""#, tag)?,
                });
            }
        }
        if !ordered.is_empty() {
            return Ok(ordered);
        }
    }

    let mut numbered = Vec::new();
    for part in on_disk {
        numbered.push((part_number(&part)?, part));
    }
    sb_js::sort_by(&mut numbered, |a, b| a.0 - b.0);
    Ok(numbered
        .into_iter()
        .map(|(_, part)| Part { part, name: None })
        .collect())
}

/// PowerPoint: one XML per slide, in the order the presentation lists them.
fn pptx_to_text(buffer: &[u8]) -> Result<ExtractedText, Error> {
    let parts = parts_in_document_order(
        buffer,
        &PackageSpec {
            list_part: "ppt/presentation.xml",
            rels_part: "ppt/_rels/presentation.xml.rels",
            item_tag: "p:sldId",
            relationship_type: "/slide",
            part_pattern: r"^ppt\/slides\/slide\d+\.xml$",
            base: "ppt/",
        },
    )?;
    let mut slides = Vec::new();
    for (index, Part { part, .. }) in parts.iter().enumerate() {
        let Some(xml) = read_part(buffer, part).filter(|t| !t.is_empty()) else {
            continue;
        };
        let text = xml_to_text(&xml, &["a:p"])?;
        if !text.is_empty() {
            slides.push(format!("--- Slide {} ---\n{text}", index + 1));
        }
    }
    Ok(non_empty(slides.join("\n\n")))
}

/// One cell's text: shared-string index, inline string, boolean, or the literal value.
fn xlsx_cell_text(attrs: &str, inner: &str, shared: &[String]) -> Result<String, Error> {
    let kind = capture(r#"\bt="([^"]+)""#, attrs)?;
    let value = capture(r"<v>([\s\S]*?)<\/v>", inner)?.unwrap_or_default();
    Ok(match kind.as_deref() {
        Some("s") => {
            let index = sb_js::number::to_number(&value);
            if index >= 0.0 && index.fract() == 0.0 && index < shared.len() as f64 {
                shared.get(index as usize).cloned().unwrap_or_default()
            } else {
                String::new()
            }
        }
        Some("inlineStr") => {
            let held = capture(r"<is>([\s\S]*?)<\/is>", inner)?.unwrap_or_default();
            xml_to_text(&held, &[])?
        }
        Some("b") => if value == "1" { "TRUE" } else { "FALSE" }.to_owned(),
        // n (the default), str, e, d: the literal is the value.
        _ => xml_to_text(&value, &[])?,
    })
}

/// Excel: every worksheet's cell grid, rows as lines and cells tab-separated.
fn xlsx_to_text(buffer: &[u8]) -> Result<ExtractedText, Error> {
    let mut shared = Vec::new();
    if let Some(xml) = read_part(buffer, "xl/sharedStrings.xml").filter(|t| !t.is_empty()) {
        for found in matches(r"<si\b[^>]*>([\s\S]*?)<\/si>", &xml)? {
            shared.push(xml_to_text(group(&found, 1), &[])?);
        }
    }

    let sheets = parts_in_document_order(
        buffer,
        &PackageSpec {
            list_part: "xl/workbook.xml",
            rels_part: "xl/_rels/workbook.xml.rels",
            item_tag: "sheet",
            relationship_type: "/worksheet",
            part_pattern: r"^xl\/worksheets\/sheet\d+\.xml$",
            base: "xl/",
        },
    )?;

    let mut out = Vec::new();
    for (index, Part { part, name }) in sheets.iter().enumerate() {
        let Some(xml) = read_part(buffer, part).filter(|t| !t.is_empty()) else {
            continue;
        };
        let mut rows = Vec::new();
        for row in matches(r"<row\b[^>]*>([\s\S]*?)<\/row>", &xml)? {
            let mut cells = Vec::new();
            for cell in matches(r"<c\b([^>]*?)(?:\/>|>([\s\S]*?)<\/c>)", group(&row, 1))? {
                cells.push(xlsx_cell_text(group(&cell, 1), group(&cell, 2), &shared)?);
            }
            let line = cells.join("\t").trim_end_matches('\t').to_owned();
            if !sb_js::trim(&line).is_empty() {
                rows.push(line);
            }
        }
        if !rows.is_empty() {
            let titled = match name.as_deref().filter(|n| !n.is_empty()) {
                Some(name) => format!(": {name}"),
                None => String::new(),
            };
            out.push(format!(
                "--- Sheet {}{titled} ---\n{}",
                index + 1,
                rows.join("\n")
            ));
        }
    }
    Ok(non_empty(out.join("\n\n")))
}

/// OpenDocument: one content.xml, same idea as Word. A damaged part is not caught here.
fn odt_to_text(buffer: &[u8]) -> Result<ExtractedText, Error> {
    let Some(content) = read_zip_entry(buffer, "content.xml")? else {
        return Ok(None);
    };
    let xml = String::from_utf8_lossy(&content);
    Ok(non_empty(xml_to_text(&xml, &["text:p", "text:h"])?))
}

/// RTF's destinations (font and colour tables and the like) are not body text. They nest, so
/// they are removed by matching braces.
fn strip_rtf_destinations(raw: &str) -> String {
    const DESTINATIONS: [&str; 6] = ["fonttbl", "colortbl", "stylesheet", "info", "pict", "*"];
    let units: Vec<char> = raw.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while let Some(&unit) = units.get(i) {
        if unit == '{' {
            let head: String = units.iter().skip(i + 1).take(23).collect();
            let named = head
                .strip_prefix('\\')
                .is_some_and(|rest| DESTINATIONS.iter().any(|d| rest.starts_with(d)));
            if named {
                // Skip the whole group, counting nested braces.
                let mut depth = 0_i64;
                while let Some(&inner) = units.get(i) {
                    if inner == '{' {
                        depth += 1;
                    } else if inner == '}' {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    i += 1;
                }
                continue;
            }
        }
        out.push(unit);
        i += 1;
    }
    out
}

/// `raw` holds one character for each byte of the file, or any text a caller has.
pub fn rtf_to_text(raw: &str) -> Result<ExtractedText, Error> {
    // Escaped braces are body text; unescaped ones are group syntax. Park the
    // escaped pair before the syntax is stripped.
    const OPEN: &str = "\u{1}";
    const CLOSE: &str = "\u{2}";

    let mut text = replace_all(
        strip_rtf_destinations(raw),
        &[
            (r"\\\{", OPEN),
            (r"\\\}", CLOSE),
            // A backslash at end of line is RTF's line continuation, not an escape.
            ("\\\\\\n", "\n"),
        ],
    )?;
    // Line-breaking control words take the space that delimits them with them.
    // The lookahead matters: \par is a prefix of \pardirnatural.
    for (source, with) in [
        (r"\\par(?![a-z])[ ]?", "\n"),
        (r"\\line(?![a-z])[ ]?", "\n"),
        (r"\\tab(?![a-z])[ ]?", "\t"),
    ] {
        text = regex(source, "giu")?.replace(&text, with).map_err(thrown)?;
    }
    // \'hh is a byte in the document's code page.
    text = regex(r"\\'([0-9a-f]{2})", "giu")?
        .replace_with(&text, |found| {
            let code = found.groups.get(1).and_then(Option::as_deref);
            code.and_then(|hex| u8::from_str_radix(hex, 16).ok())
                .map(|byte| char::from(byte).to_string())
                .unwrap_or_default()
        })
        .map_err(thrown)?;
    text = replace_all(text, &[(r"\\\\", "\u{3}")])?;
    text = regex(r"\\[a-z]+-?\d*[ ]?", "giu")?
        .replace(&text, "")
        .map_err(thrown)?;
    let text = replace_all(
        text,
        &[
            ("[{}]", ""),
            (OPEN, "{"),
            (CLOSE, "}"),
            (r"\u0003", "\\"),
            (r"[ \t]{2,}", " "),
            (r"\n{3,}", "\n\n"),
        ],
    )?;
    Ok(non_empty(sb_js::trim(&text).to_owned()))
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    haystack
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|at| at + from)
}

/// PDF: the text-showing operators inside the content streams. No OCR and no decryption; both
/// give `None`.
pub fn pdf_to_text(buffer: &[u8]) -> Result<ExtractedText, Error> {
    let mut pieces = Vec::new();
    let mut cursor = 0;

    while cursor < buffer.len() {
        let Some(start) = find(buffer, b"stream", cursor) else {
            break;
        };
        let Some(end) = find(buffer, b"endstream", start) else {
            break;
        };

        // Skip the EOL that follows the `stream` keyword.
        let mut data_start = start + "stream".chars().count();
        if buffer.get(data_start) == Some(&b'\r') {
            data_start += 1;
        }
        if buffer.get(data_start) == Some(&b'\n') {
            data_start += 1;
        }

        let chunk = buffer.get(data_start..end).unwrap_or_default();
        // Not this encoding; try the next, then fall back to the raw bytes.
        let decoded = zlib::decompress(chunk, ZLIB).or_else(|_| zlib::decompress(chunk, RAW));
        pieces.push(latin1(decoded.as_deref().unwrap_or(chunk)));
        cursor = end + "endstream".chars().count();
    }

    let mut shown = String::new();
    let mut begins = regex(r"\bBT\b", "u")?;
    let mut shows = regex(r"\bT[jJ]\b", "u")?;
    for content in &pieces {
        // Only content streams hold shown text.
        if !begins.test(content).map_err(thrown)? || !shows.test(content).map_err(thrown)? {
            continue;
        }
        // (literal) Tj  and  [(a) -250 (b)] TJ
        for found in matches(r"\((?:\\.|[^\\()])*\)", content)? {
            let literal = group(&found, 0);
            let literal = literal.strip_prefix('(').unwrap_or(literal);
            let literal = literal.strip_suffix(')').unwrap_or(literal).to_owned();
            let text = replace_all(
                literal,
                &[
                    (r"\\([()\\])", "$1"),
                    (r"\\n", "\n"),
                    (r"\\t", "\t"),
                    (r"\\r", ""),
                ],
            )?;
            let text = regex(r"\\[0-7]{1,3}", "gu")?
                .replace_with(&text, |o| {
                    let digits = o.groups.first().and_then(Option::as_deref).unwrap_or("");
                    let code = u32::from_str_radix(digits.trim_start_matches('\\'), 8);
                    code.ok()
                        .and_then(char::from_u32)
                        .map(String::from)
                        .unwrap_or_default()
                })
                .map_err(thrown)?;
            if !sb_js::trim(&text).is_empty() {
                shown.push_str(&text);
            }
        }
    }

    // Layout positioning produces long runs of spaces.
    let joined = replace_all(shown, &[(r"[ \t]{3,}", " "), (r"\n{3,}", "\n\n")])?;
    Ok(non_empty(sb_js::trim(&joined).to_owned()))
}

/// Extensions this reads as something other than plain UTF-8.
pub const RICH_DOCUMENT_EXTENSIONS: [&str; 6] = [".docx", ".pdf", ".pptx", ".xlsx", ".odt", ".rtf"];

/// The readable text of a document, whichever container it arrived in. `None` when the bytes
/// hold no text this can reach.
pub fn extract_document_text(path: &str, raw: &[u8]) -> Result<ExtractedText, Error> {
    let lower = to_lower_case(path);
    let zipped = |read: fn(&[u8]) -> Result<ExtractedText, Error>| {
        if looks_like_zip(raw) {
            read(raw)
        } else {
            Ok(None)
        }
    };

    if lower.ends_with(".docx") {
        return zipped(docx_to_text);
    }
    if lower.ends_with(".pptx") {
        return zipped(pptx_to_text);
    }
    if lower.ends_with(".xlsx") {
        return zipped(xlsx_to_text);
    }
    if lower.ends_with(".odt") {
        return zipped(odt_to_text);
    }
    if lower.ends_with(".rtf") {
        return rtf_to_text(&latin1(raw));
    }
    if lower.ends_with(".pdf") {
        return pdf_to_text(raw);
    }

    Ok(Some(String::from_utf8_lossy(raw).into_owned()))
}
