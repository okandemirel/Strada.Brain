//! `procedural-overwrite.ts`: the procedural path draws a flat stand-in, so it may only replace
//! one: a file that measures as a placeholder, or a shape this path drew itself.

use sb_js::JsString;
use sb_verify::agents::autonomy::built_as_specified::is_placeholder_grade_png;
use sha2::{Digest, Sha256};

use super::png_chunk::png_chunk;
use crate::fsx;

/// tEXt keyword under which a procedural render records the pixels it drew.
const STAMP_KEY: &str = "strada-procedural";
/// The closing IEND chunk: length, type and CRC, no data.
const IEND_BYTES: usize = 12;

/// Every chunk of a PNG as (type, data), stopping at the first that does not fit.
fn chunks_of(png: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut chunks = Vec::new();
    let mut at = 8;
    while at + 12 <= png.len() {
        let mut length = [0; 4];
        length.copy_from_slice(&png[at..at + 4]);
        let length = u32::from_be_bytes(length) as usize;
        if at + 12 + length > png.len() {
            break;
        }
        // `toString("ascii")` drops the high bit of each byte.
        let mut kind = [0; 4];
        kind.copy_from_slice(&png[at + 4..at + 8]);
        chunks.push((kind.map(|b| b & 0x7f), &png[at + 8..at + 8 + length]));
        at += 12 + length;
    }
    chunks
}

/// The stamp of these pixels: it stops matching as soon as the image is redrawn.
fn stamp_of(chunks: &[([u8; 4], &[u8])]) -> Vec<u8> {
    let mut hash = Sha256::new();
    for (kind, data) in chunks {
        if kind == b"IDAT" {
            hash.update(data);
        }
    }
    let digest: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!("{STAMP_KEY}\0{digest}").into_bytes()
}

#[must_use]
pub fn stamp_procedural(png: &[u8]) -> Vec<u8> {
    let end = png.len().saturating_sub(IEND_BYTES);
    let (body, tail) = png.split_at(end);
    let stamp = png_chunk("tEXt", &stamp_of(&chunks_of(png)));
    [body, &stamp, tail].concat()
}

fn is_own_render(full_path: &str) -> bool {
    let Ok(bytes) = fsx::read(full_path) else {
        return false;
    };
    let chunks = chunks_of(&bytes);
    let expected = stamp_of(&chunks);
    chunks
        .iter()
        .any(|(kind, data)| kind == b"tEXt" && *data == expected.as_slice())
}

/// Why the procedural path must leave the file at `full_path` alone, or nothing when it may
/// write.
#[must_use]
pub fn kept_art_refusal(full_path: &str, rel_file: &JsString) -> Option<JsString> {
    if !fsx::exists(full_path) || is_placeholder_grade_png(full_path) || is_own_render(full_path) {
        return None;
    }
    let mut out = JsString::from("Error: ");
    out.push(rel_file);
    out.push_str(
        " already holds a file that is not a placeholder, so it was KEPT and nothing was written. \
         A procedural shape is a stand-in: pass another name or path for one, or draw real art \
         with provider \"local\".",
    );
    Some(out)
}
