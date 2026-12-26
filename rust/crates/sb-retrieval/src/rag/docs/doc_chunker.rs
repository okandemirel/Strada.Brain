//! `rag/docs/doc-chunker.ts`: framework documentation (markdown, XML doc comments, C# examples)
//! as chunks for embedding.

use sb_contracts::rag::docs::doc_rag_interface::{
    DocSourceType, FrameworkDocChunk, FrameworkDocFields, PackageRoot,
};
use sb_contracts::rag::types::{BaseChunk, ChunkKind, DocChunkKind, DocFields};
use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString, Regex};
use sha2::{Digest, Sha256};

use crate::rag::chunker::compute_content_hash;

/// The most units of one chunk, unless the caller states it.
const MAX_CHUNK_CHARS: f64 = 2000.0;

fn chunk_id(package: &str, version: &str, file_path: &str, index: usize) -> String {
    Sha256::digest(format!("{package}:{version}:{file_path}:{index}").as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn chunk_kind(source: &DocSourceType) -> DocChunkKind {
    match source {
        DocSourceType::FrameworkReadme | DocSourceType::ProjectReadme => DocChunkKind::Readme,
        DocSourceType::FrameworkChangelog => DocChunkKind::Changelog,
        _ => DocChunkKind::Markdown,
    }
}

/// What the three chunkers differ in.
struct Piece {
    index: usize,
    content: JsString,
    content_hash: String,
    kind: DocChunkKind,
    title: Option<JsString>,
    section: Option<JsString>,
    hierarchy: Option<Vec<JsString>>,
    source: DocSourceType,
}

/// A chunk, with its members in the order the original's literal has them.
fn framework_chunk(
    piece: Piece,
    file_path: &str,
    package: &PackageRoot,
    now: f64,
) -> FrameworkDocChunk {
    let id = chunk_id(&package.name, &package.version, file_path, piece.index);
    let text = |s: &str| Value::String(s.into());
    let mut members = Object::new();
    members.insert("id", text(&id));
    members.insert("content", Value::String(piece.content.clone()));
    members.insert("contentHash", text(&piece.content_hash));
    members.insert("filePath", text(file_path));
    members.insert("indexedAt", Value::Number(now));
    members.insert("kind", text(piece.kind.as_str()));
    if let Some(title) = &piece.title {
        members.insert("title", Value::String(title.clone()));
    }
    if let Some(section) = &piece.section {
        members.insert("section", Value::String(section.clone()));
    }
    if let Some(hierarchy) = &piece.hierarchy {
        let names = hierarchy.iter().cloned().map(Value::String).collect();
        members.insert("hierarchy", Value::Array(names));
    }
    members.insert("packageName", text(&package.name));
    members.insert("packageVersion", text(&package.version));
    members.insert("docSource", text(piece.source.as_str()));
    FrameworkDocChunk {
        base: BaseChunk {
            id,
            content: piece.content,
            content_hash: piece.content_hash,
            file_content_hash: None,
            file_path: file_path.to_owned(),
            indexed_at: now,
            embedding: None,
            read_from: members,
        },
        body: FrameworkDocFields {
            doc: DocFields {
                kind: ChunkKind::Doc(piece.kind),
                title: piece.title,
                section: piece.section,
                hierarchy: piece.hierarchy,
            },
            package_name: package.name.clone(),
            package_version: package.version.clone(),
            doc_source: piece.source,
        },
    }
}

/// `text.split(/\n\n+/)`.
fn paragraphs(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("\n\n") {
        let (head, tail) = rest.split_at(at);
        out.push(head);
        rest = tail.trim_start_matches('\n');
    }
    out.push(rest);
    out
}

struct Section<'a> {
    file_path: &'a str,
    package: &'a PackageRoot,
    source: DocSourceType,
    now: f64,
    title: String,
    hierarchy: Vec<String>,
    chunks: Vec<FrameworkDocChunk>,
}

impl Section<'_> {
    fn push(&mut self, text: &str) {
        let above = self.hierarchy.len().checked_sub(2);
        let piece = Piece {
            index: self.chunks.len(),
            content: text.into(),
            content_hash: compute_content_hash(&text.into()),
            kind: chunk_kind(&self.source),
            title: (!self.title.is_empty()).then(|| self.title.as_str().into()),
            section: above
                .and_then(|at| self.hierarchy.get(at))
                .map(|s| s.as_str().into()),
            hierarchy: (!self.hierarchy.is_empty())
                .then(|| self.hierarchy.iter().map(|s| s.as_str().into()).collect()),
            source: self.source.clone(),
        };
        let chunk = framework_chunk(piece, self.file_path, self.package, self.now);
        self.chunks.push(chunk);
    }

    /// The lines gathered since the last heading; a large section is cut between paragraphs.
    fn flush(&mut self, lines: &[&str], max_chars: f64) {
        let joined = lines.join("\n");
        let text = sb_js::trim(&joined);
        if text.is_empty() {
            return;
        }
        if sb_js::len16(text) as f64 <= max_chars || max_chars.is_nan() {
            self.push(text);
            return;
        }
        let mut buffer = String::new();
        for paragraph in paragraphs(text) {
            let length = (sb_js::len16(&buffer) + sb_js::len16(paragraph)) as f64;
            if length > max_chars && !buffer.is_empty() {
                self.push(sb_js::trim(&buffer));
                buffer = paragraph.to_owned();
            } else {
                if !buffer.is_empty() {
                    buffer.push_str("\n\n");
                }
                buffer.push_str(paragraph);
            }
        }
        if !sb_js::trim(&buffer).is_empty() {
            self.push(sb_js::trim(&buffer));
        }
    }
}

/// One chunk for each section under a heading of level 1 to 4.
pub fn chunk_markdown(
    content: &str,
    file_path: &str,
    package: &PackageRoot,
    source: DocSourceType,
    max_chunk_chars: Option<f64>,
) -> Result<Vec<FrameworkDocChunk>, JsError> {
    let max_chars = max_chunk_chars.unwrap_or(MAX_CHUNK_CHARS);
    let mut heading = Regex::new(r"^(#{1,4})\s+(.+)", "")?;
    let mut section = Section {
        file_path,
        package,
        source,
        now: sb_rt::date_now(),
        title: String::new(),
        hierarchy: Vec::new(),
        chunks: Vec::new(),
    };
    let mut lines = Vec::new();
    for line in content.split('\n') {
        // Only a line that starts with `#` can be a heading.
        let found = if line.starts_with('#') {
            heading.exec(line)?
        } else {
            None
        };
        let Some(found) = found else {
            lines.push(line);
            continue;
        };
        section.flush(&lines, max_chars);
        lines.clear();
        let group = |i: usize| found.groups.get(i).cloned().flatten().unwrap_or_default();
        section.title = sb_js::trim(&group(2)).to_owned();
        let level = group(1).chars().count();
        section.hierarchy.truncate(level.saturating_sub(1));
        section.hierarchy.push(section.title.clone());
    }
    section.flush(&lines, max_chars);
    Ok(section.chunks)
}

/// One chunk for each block of `///` comments that says more than ten units.
pub fn chunk_xml_docs(
    content: &str,
    file_path: &str,
    package: &PackageRoot,
) -> Result<Vec<FrameworkDocChunk>, JsError> {
    let now = sb_rt::date_now();
    let mut chunks = Vec::new();
    let mut prefix = Regex::new(r"^\/\/\/\s?", "")?;
    let mut declaration = Regex::new(
        r"(?:public|protected|internal)\s+(?:abstract\s+|static\s+|virtual\s+|override\s+|async\s+)*(?:class|struct|interface|enum|void|[\w<>\[\],\s]+)\s+(\w+)",
        "",
    )?;
    let mut replacements = [
        (Regex::new(r"<\/?summary>", "g")?, ""),
        (Regex::new(r#"<param name="(\w+)">"#, "g")?, "- **$1**: "),
        (Regex::new(r"<\/param>", "g")?, ""),
        (Regex::new(r"<returns>", "g")?, "**Returns**: "),
        (Regex::new(r"<\/returns>", "g")?, ""),
        (Regex::new(r"<\/?remarks>", "g")?, ""),
        (Regex::new(r#"<see cref="([^"]+)"[^/]*\/>"#, "g")?, "`$1`"),
    ];

    let mut doc_lines: Vec<String> = Vec::new();
    for line in content.split('\n') {
        let line = sb_js::trim(line);
        if line.starts_with("///") {
            doc_lines.push(prefix.replace(line, "")?);
            continue;
        }
        if doc_lines.is_empty() {
            continue;
        }
        // The declaration that follows the comment.
        let symbol = declaration
            .exec(line)?
            .and_then(|found| found.groups.get(1).cloned().flatten())
            .unwrap_or_else(|| "unknown".to_owned());
        let mut text = doc_lines.join("\n");
        for (pattern, replacement) in &mut replacements {
            text = pattern.replace(&text, replacement)?;
        }
        let text = sb_js::trim(&text);
        if sb_js::len16(text) > 10 {
            let name = JsString::from(symbol.as_str());
            let piece = Piece {
                index: chunks.len(),
                content: format!("{symbol}: {text}").into(),
                content_hash: compute_content_hash(&text.into()),
                kind: DocChunkKind::XmlDoc,
                title: Some(name.clone()),
                section: None,
                hierarchy: Some(vec![name]),
                source: DocSourceType::XmlDocComment,
            };
            chunks.push(framework_chunk(piece, file_path, package, now));
        }
        doc_lines.clear();
    }
    Ok(chunks)
}

/// A C# example: one chunk when it is small, else one for each test method.
pub fn chunk_csharp_example(
    content: &str,
    file_path: &str,
    package: &PackageRoot,
    max_chunk_chars: Option<f64>,
) -> Result<Vec<FrameworkDocChunk>, JsError> {
    let max_chars = max_chunk_chars.unwrap_or(MAX_CHUNK_CHARS);
    let now = sb_rt::date_now();
    let file_name = file_path
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .replacen(".cs", "", 1);
    let example = |index: usize, text: JsString, hashed: &str, title: &str| {
        let piece = Piece {
            index,
            content: text,
            content_hash: compute_content_hash(&hashed.into()),
            kind: DocChunkKind::ApiDoc,
            title: Some(title.into()),
            section: None,
            hierarchy: None,
            source: DocSourceType::FrameworkExample,
        };
        framework_chunk(piece, file_path, package, now)
    };

    if sb_js::len16(content) as f64 <= max_chars {
        return Ok(vec![example(0, content.into(), content, &file_name)]);
    }

    let marker = Regex::new(r"\[(Test|TestCase|UnityTest)[^\]]*\]\s*\n\s*public\s+", "g")?;
    let mut method = Regex::new(r"(?:void|async\s+\w+)\s+(\w+)\s*\(", "")?;
    let lines: Vec<&str> = content.split('\n').collect();

    // The line each marked method starts on.
    let units: Vec<u16> = content.encode_utf16().collect();
    let (mut at, mut line) = (0, 0);
    let mut starts = Vec::new();
    for found in marker.match_all(content)? {
        let passed = units.get(at..found.index).unwrap_or_default();
        line += passed.iter().filter(|&&u| u == u16::from(b'\n')).count();
        at = found.index;
        starts.push(line);
    }

    let mut chunks = Vec::new();
    for (i, &start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(lines.len());
        let joined = lines.get(start..end).unwrap_or_default().join("\n");
        let text = sb_js::trim(&joined);
        if text.is_empty() {
            continue;
        }
        let title = method
            .exec(text)?
            .and_then(|found| found.groups.get(1).cloned().flatten())
            .unwrap_or_else(|| format!("test_{}", chunks.len()));
        chunks.push(example(chunks.len(), text.into(), text, &title));
    }

    // With no test method the start of the content is the one chunk.
    if chunks.is_empty() {
        let cut = if max_chars.is_nan() {
            0
        } else {
            max_chars as i64
        };
        let head = JsString::from(content).substring(0, Some(cut));
        chunks.push(example(0, head, content, &file_name));
    }
    Ok(chunks)
}
