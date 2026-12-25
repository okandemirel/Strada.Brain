//! `vault/chunker.ts`. Lengths and cuts are in UTF-16 code units.

use sb_contracts::vault::vault_interface::VaultChunk;
use sb_js::{JsString, is_js_space};
use sb_log::{Meta, get_logger_safe};

use super::env_helpers::parse_positive_int_env;
use super::hash::chunk_id_for;

const CHARS_PER_TOKEN: usize = 4;
const MAX_CHARS: usize = 400 * CHARS_PER_TOKEN;
const DEFAULT_MAX_CHUNKS_PER_FILE: f64 = 200.0;

const CR: u16 = b'\r' as u16;
const LF: u16 = b'\n' as u16;

/// `split(/\r?\n/)`.
fn split_lines(content: &[u16]) -> Vec<&[u16]> {
    let mut lines: Vec<&[u16]> = content.split(|u| *u == LF).collect();
    let last = lines.len() - 1;
    for (at, line) in lines.iter_mut().enumerate() {
        if at < last
            && let Some((&CR, before)) = line.split_last()
        {
            *line = before;
        }
    }
    lines
}

/// `/^##\s+/`.
fn is_heading(line: &[u16]) -> bool {
    let hash = u16::from(b'#');
    matches!(line, [a, b, c, ..] if *a == hash && *b == hash
        && char::from_u32(u32::from(*c)).is_some_and(is_js_space))
}

fn chunk_markdown(path: &str, content: &JsString) -> Vec<VaultChunk> {
    let mut sections: Vec<(usize, Vec<&[u16]>)> = Vec::new();
    let mut start = 1;
    let mut body: Vec<&[u16]> = Vec::new();
    for (i, line) in split_lines(content.units()).into_iter().enumerate() {
        if is_heading(line) && !body.is_empty() {
            sections.push((start, std::mem::replace(&mut body, vec![line])));
            start = i + 1;
        } else {
            body.push(line);
        }
    }
    if !body.is_empty() {
        sections.push((start, body));
    }
    sections
        .into_iter()
        .flat_map(|(start, body)| split_if_oversized(path, &body.join(&LF), start))
        .collect()
}

/// `\r\n?` becomes `\n`.
fn normalize_newlines(body: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(body.len());
    let mut after_cr = false;
    for &unit in body {
        match unit {
            CR => out.push(LF),
            LF if after_cr => {}
            _ => out.push(unit),
        }
        after_cr = unit == CR;
    }
    out
}

fn split_if_oversized(path: &str, body: &[u16], start_line: usize) -> Vec<VaultChunk> {
    let normalized = normalize_newlines(body);
    if normalized.len() <= MAX_CHARS {
        let end_line = start_line + normalized.split(|u| *u == LF).count() - 1;
        return vec![make_chunk(path, start_line, end_line, &normalized)];
    }
    let mut out = Vec::new();
    let mut buf: Vec<&[u16]> = Vec::new();
    let mut buf_chars = 0;
    let mut buf_start = start_line;
    let flush = |out: &mut Vec<VaultChunk>, buf: &mut Vec<&[u16]>, buf_start: usize| {
        let end = buf_start + buf.len() - 1;
        out.push(make_chunk(path, buf_start, end, &buf.join(&LF)));
        buf.clear();
    };
    for (i, line) in normalized.split(|u| *u == LF).enumerate() {
        if line.len() > MAX_CHARS {
            if !buf.is_empty() {
                flush(&mut out, &mut buf, buf_start);
                buf_chars = 0;
            }
            for slice in line.chunks(MAX_CHARS) {
                out.push(make_chunk(path, start_line + i, start_line + i, slice));
            }
            buf_start = start_line + i + 1;
            continue;
        }
        if buf_chars + line.len() + 1 > MAX_CHARS && !buf.is_empty() {
            flush(&mut out, &mut buf, buf_start);
            buf_chars = 0;
            buf_start = start_line + i;
        }
        buf.push(line);
        buf_chars += line.len() + 1;
    }
    if !buf.is_empty() {
        flush(&mut out, &mut buf, buf_start);
    }
    out
}

fn make_chunk(path: &str, start_line: usize, end_line: usize, body: &[u16]) -> VaultChunk {
    let content = JsString::from_units(body.to_vec());
    VaultChunk {
        chunk_id: chunk_id_for(path, start_line as f64, &content),
        path: path.to_owned(),
        start_line: start_line as f64,
        end_line: end_line as f64,
        token_count: body.len().div_ceil(CHARS_PER_TOKEN) as f64,
        content,
    }
}

/// `chunkFile`: markdown is cut at `##` headings, and whatever is over the size at line ends.
/// The chunks over `VAULT_MAX_CHUNKS_PER_FILE` are dropped, with a warning.
pub fn chunk_file(path: &str, content: &JsString, lang: &str) -> Vec<VaultChunk> {
    let mut chunks = if lang == "markdown" {
        chunk_markdown(path, content)
    } else {
        split_if_oversized(path, content.units(), 1)
    };
    let cap = parse_positive_int_env("VAULT_MAX_CHUNKS_PER_FILE", DEFAULT_MAX_CHUNKS_PER_FILE);
    if chunks.len() as f64 > cap {
        let mut meta = Meta::new();
        meta.insert("op", "chunker-cap");
        meta.insert("path", path);
        meta.insert("attemptedChunks", chunks.len() as f64);
        meta.insert("capped", cap);
        let _ = get_logger_safe().warn(
            "[chunker] per-file chunk cap exceeded; truncating",
            Some(meta),
        );
        chunks.truncate(cap as usize);
    }
    chunks
}
