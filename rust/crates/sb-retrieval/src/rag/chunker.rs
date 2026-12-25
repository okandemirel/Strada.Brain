//! `rag/chunker.ts`: a C# file cut into chunks by what `csharp_parser` finds in it. Text is
//! measured and cut in UTF-16 units.

use sb_codeintel::intelligence::csharp_parser::{CSharpFileInfo, ParsedClass, parse_csharp_file};
use sb_contracts::rag::types::{BaseChunk, ChunkKind, CodeChunk, CodeChunkKind, CodeFields};
use sb_js::json::Object;
use sb_js::{JsError, JsString, trim_units};
use sha2::{Digest, Sha256};

pub const MAX_CHUNK_CHARS: usize = 1500;
pub const MAX_FILE_SIZE: usize = 1024 * 1024;

/// 16 hex characters of the SHA-256 of the UTF-8 of `text`.
fn short_hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A lone surrogate is hashed as the replacement character, as Node's `update` writes it.
pub fn compute_content_hash(content: &JsString) -> String {
    short_hash(&content.to_string_lossy())
}

fn compute_chunk_id(file_path: &str, start_line: usize, end_line: usize) -> String {
    short_hash(&format!("{file_path}:{start_line}:{end_line}"))
}

/// The lines of a block, both 1-based and inclusive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BraceRange {
    pub start_line: f64,
    pub end_line: f64,
}

/// Scans from the declaration line for the brace that closes its body, passing over strings,
/// characters and comments. Nothing when there is no body.
pub fn find_brace_range(content: &[u16], declaration_line: f64) -> Option<BraceRange> {
    let lines: Vec<&[u16]> = content.split(|&u| u == u16::from(b'\n')).collect();
    let start_index = declaration_line - 1.0;

    let mut char_pos = 0_usize;
    let mut l = 0_usize;
    while (l as f64) < start_index && char_pos < content.len() {
        char_pos += lines.get(l).map_or(0, |line| line.len()) + 1;
        l += 1;
    }

    let mut depth = 0_i64;
    let mut open_brace_line: Option<f64> = None;
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    let mut in_string = false;
    let mut in_char = false;
    let mut in_verbatim = false;

    let mut i = char_pos;
    let mut current_line = declaration_line;
    let unit = |c: u8| u16::from(c);

    while let Some(&ch) = content.get(i) {
        let next = content.get(i + 1).copied();

        if ch == unit(b'\n') {
            current_line += 1.0;
            in_line_comment = false;
            i += 1;
            continue;
        }

        if !in_string && !in_char && !in_verbatim && !in_block_comment && !in_line_comment {
            if ch == unit(b'/') && next == Some(unit(b'/')) {
                in_line_comment = true;
                i += 2;
                continue;
            }
            if ch == unit(b'/') && next == Some(unit(b'*')) {
                in_block_comment = true;
                i += 2;
                continue;
            }
        }

        if in_block_comment {
            if ch == unit(b'*') && next == Some(unit(b'/')) {
                in_block_comment = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }

        if in_line_comment {
            i += 1;
            continue;
        }

        if !in_string && !in_char && !in_verbatim && ch == unit(b'@') && next == Some(unit(b'"')) {
            in_verbatim = true;
            i += 2;
            continue;
        }

        if in_verbatim {
            if ch == unit(b'"') {
                if next == Some(unit(b'"')) {
                    i += 2;
                    continue;
                }
                in_verbatim = false;
            }
            i += 1;
            continue;
        }

        if !in_char && !in_string && ch == unit(b'"') {
            in_string = true;
            i += 1;
            continue;
        }

        if in_string {
            if ch == unit(b'\\') {
                i += 2;
                continue;
            }
            if ch == unit(b'"') {
                in_string = false;
            }
            i += 1;
            continue;
        }

        if !in_char && !in_string && ch == unit(b'\'') {
            in_char = true;
            i += 1;
            continue;
        }

        if in_char {
            if ch == unit(b'\\') {
                i += 2;
                continue;
            }
            if ch == unit(b'\'') {
                in_char = false;
            }
            i += 1;
            continue;
        }

        if ch == unit(b'{') {
            if open_brace_line.is_none() {
                open_brace_line = Some(current_line);
            }
            depth += 1;
            i += 1;
            continue;
        }

        if ch == unit(b'}') {
            // A brace closed before one was opened is the parent's.
            let start_line = open_brace_line?;
            depth -= 1;
            if depth == 0 {
                return Some(BraceRange {
                    start_line,
                    end_line: current_line,
                });
            }
            i += 1;
            continue;
        }

        if ch == unit(b';') && open_brace_line.is_none() {
            return None;
        }

        i += 1;
    }

    None
}

/// The text of lines `[start_line, end_line]`, both 1-based; `slice` then `join`.
fn extract_lines(lines: &[&[u16]], start_line: usize, end_line: usize) -> Vec<u16> {
    let end = end_line.min(lines.len());
    let start = start_line.saturating_sub(1).min(end);
    lines
        .get(start..end)
        .unwrap_or_default()
        .join(&[u16::from(b'\n')][..])
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn build_context_header(file_path: &str, class: &ParsedClass) -> Vec<u16> {
    let mut out = units(&format!("// File: {file_path}\n// Class: "));
    out.extend_from_slice(class.name.units());
    match class.base_class.as_ref().filter(|base| !base.is_empty()) {
        Some(base) => {
            out.extend(units(" : "));
            out.extend_from_slice(base.units());
        }
        None if !class.interfaces.is_empty() => {
            out.extend(units(" : "));
            let names: Vec<&[u16]> = class.interfaces.iter().map(JsString::units).collect();
            out.extend(names.join(&units(", ")[..]));
        }
        None => {}
    }
    out.push(u16::from(b'\n'));
    out
}

/// What one chunk has besides what all chunks of a file share.
struct Piece {
    content: Vec<u16>,
    start_line: usize,
    end_line: usize,
    kind: CodeChunkKind,
    symbol: Option<JsString>,
    parent_symbol: Option<JsString>,
    namespace: JsString,
}

fn chunk(file_path: &str, now: f64, piece: Piece) -> CodeChunk {
    let content = JsString::from_units(piece.content);
    CodeChunk {
        base: BaseChunk {
            id: compute_chunk_id(file_path, piece.start_line, piece.end_line),
            content_hash: compute_content_hash(&content),
            content,
            file_content_hash: None,
            file_path: file_path.to_owned(),
            indexed_at: now,
            embedding: None,
            read_from: Object::new(),
        },
        body: CodeFields {
            kind: ChunkKind::Code(piece.kind),
            start_line: piece.start_line as f64,
            end_line: piece.end_line as f64,
            symbol: piece.symbol,
            parent_symbol: piece.parent_symbol,
            namespace: Some(piece.namespace).filter(|n| !n.is_empty()),
            language: "csharp".to_owned(),
            access_modifier: None,
            type_parameters: None,
        },
    }
}

/// The line that closes the body declared at `line`.
fn end_of(content: &[u16], line: usize) -> Option<usize> {
    // A line counted from a whole line is whole.
    find_brace_range(content, line as f64).map(|range| range.end_line as usize)
}

/// The chunks of one C# file: none for a file over [`MAX_FILE_SIZE`] units or of blanks. Fails
/// where the parser does.
pub fn chunk_csharp_file(file_path: &str, content: &JsString) -> Result<Vec<CodeChunk>, JsError> {
    let text = content.units();
    if text.len() > MAX_FILE_SIZE || trim_units(text).is_empty() {
        return Ok(Vec::new());
    }

    let info: CSharpFileInfo = parse_csharp_file(text, file_path)?;
    let lines: Vec<&[u16]> = text.split(|&u| u == u16::from(b'\n')).collect();
    let now = sb_rt::date_now();
    let mut chunks = Vec::new();

    let first_type_line = info
        .classes
        .iter()
        .map(|c| c.line_number)
        .chain(info.structs.iter().map(|s| s.line_number))
        .min()
        .unwrap_or(lines.len() + 1);

    let header_end = first_type_line.saturating_sub(1).max(1);
    let mut header = extract_lines(&lines, 1, header_end);
    header.truncate(
        sb_js::trim_end(&String::from_utf16_lossy(&header))
            .encode_utf16()
            .count(),
    );
    if !trim_units(&header).is_empty() {
        chunks.push(chunk(
            file_path,
            now,
            Piece {
                content: header,
                start_line: 1,
                end_line: header_end,
                kind: CodeChunkKind::FileHeader,
                symbol: None,
                parent_symbol: None,
                namespace: info.namespace.clone(),
            },
        ));
    }

    // A struct is one chunk; ECS structs are small.
    for item in &info.structs {
        let Some(end_line) = end_of(text, item.line_number) else {
            continue;
        };
        chunks.push(chunk(
            file_path,
            now,
            Piece {
                content: extract_lines(&lines, item.line_number, end_line),
                start_line: item.line_number,
                end_line,
                kind: CodeChunkKind::Struct,
                symbol: Some(item.name.clone()),
                parent_symbol: None,
                namespace: item.namespace.clone(),
            },
        ));
    }

    for class in &info.classes {
        let Some(class_end) = end_of(text, class.line_number) else {
            continue;
        };
        let body = extract_lines(&lines, class.line_number, class_end);
        if body.len() <= MAX_CHUNK_CHARS {
            chunks.push(chunk(
                file_path,
                now,
                Piece {
                    content: body,
                    start_line: class.line_number,
                    end_line: class_end,
                    kind: CodeChunkKind::Class,
                    symbol: Some(class.name.clone()),
                    parent_symbol: None,
                    namespace: class.namespace.clone(),
                },
            ));
            continue;
        }

        // A large class gives one chunk for each method and constructor in its lines.
        let header = build_context_header(file_path, class);
        let inside = |line: usize| line >= class.line_number && line <= class_end;
        let methods = info
            .methods
            .iter()
            .filter(|m| inside(m.line_number))
            .map(|m| (m.line_number, CodeChunkKind::Method, &m.name));
        let constructors = info
            .constructors
            .iter()
            .filter(|c| c.class_name == class.name && inside(c.line_number))
            .map(|c| (c.line_number, CodeChunkKind::Constructor, &c.class_name));
        for (line, kind, name) in methods.chain(constructors) {
            let Some(end_line) = end_of(text, line) else {
                continue;
            };
            let mut content = header.clone();
            content.extend(extract_lines(&lines, line, end_line));
            chunks.push(chunk(
                file_path,
                now,
                Piece {
                    content,
                    start_line: line,
                    end_line,
                    kind,
                    symbol: Some(name.clone()),
                    parent_symbol: Some(class.name.clone()),
                    namespace: class.namespace.clone(),
                },
            ));
        }
    }

    Ok(chunks)
}
