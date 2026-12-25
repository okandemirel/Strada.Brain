//! `agents/tools/docx-text.ts`: the text of a .docx, without a dependency. A .docx is a ZIP
//! whose `word/document.xml` holds the body.

use sb_js::number::number_to_string;

use super::zlib::{self, RAW};
use crate::error::Error;

const SIGNATURE_CENTRAL_END: u32 = 0x0605_4b50;
const SIGNATURE_CENTRAL_FILE: u32 = 0x0201_4b50;
const SIGNATURE_LOCAL_FILE: u32 = 0x0403_4b50;

/// `Buffer#readUInt{16,32}LE`, with the `RangeError` of a read past the end.
fn read_le<const N: usize>(buffer: &[u8], offset: u64) -> Result<[u8; N], Error> {
    let found = usize::try_from(offset)
        .ok()
        .and_then(|at| buffer.get(at..at.checked_add(N)?))
        .and_then(|bytes| <[u8; N]>::try_from(bytes).ok());
    found.ok_or_else(|| {
        Error::Document(match buffer.len().checked_sub(N) {
            Some(last) => format!(
                "RangeError [ERR_OUT_OF_RANGE]: The value of \"offset\" is out of range. It must be >= 0 and <= {last}. Received {}",
                received(offset)
            ),
            None => "RangeError [ERR_BUFFER_OUT_OF_BOUNDS]: Attempt to access memory outside buffer bounds".to_owned(),
        })
    })
}

/// Node writes a number over 2^32 with separators.
fn received(value: u64) -> String {
    let plain = number_to_string(value as f64);
    if value <= 1 << 32 {
        return plain;
    }
    let mut grouped = String::new();
    for (i, digit) in plain.chars().enumerate() {
        if i > 0 && (plain.chars().count() - i).is_multiple_of(3) {
            grouped.push('_');
        }
        grouped.push(digit);
    }
    grouped
}

fn u16_at(buffer: &[u8], offset: u64) -> Result<u64, Error> {
    Ok(u64::from(u16::from_le_bytes(read_le(buffer, offset)?)))
}

fn u32_at(buffer: &[u8], offset: u64) -> Result<u32, Error> {
    Ok(u32::from_le_bytes(read_le(buffer, offset)?))
}

/// `buffer.subarray(start, end)`, which clamps.
fn subarray(buffer: &[u8], start: u64, end: u64) -> &[u8] {
    let clamp = |at: u64| usize::try_from(at).map_or(buffer.len(), |at| at.min(buffer.len()));
    let (start, end) = (clamp(start), clamp(end));
    buffer.get(start..end.max(start)).unwrap_or_default()
}

/// Is this buffer a ZIP container, which is what a .docx is?
pub fn looks_like_zip(buffer: &[u8]) -> bool {
    buffer.len() > 4 && matches!(u32_at(buffer, 0), Ok(SIGNATURE_LOCAL_FILE))
}

/// The end-of-central-directory record, scanning back over the comment.
fn end_of_directory(buffer: &[u8]) -> Result<Option<u64>, Error> {
    let length = buffer.len() as i64;
    let mut i = length - 22;
    while i >= 0 && i > length - 22 - 65_535 {
        if u32_at(buffer, i as u64)? == SIGNATURE_CENTRAL_END {
            return Ok(Some(i as u64));
        }
        i -= 1;
    }
    Ok(None)
}

fn name_at(buffer: &[u8], offset: u64, length: u64) -> String {
    String::from_utf8_lossy(subarray(buffer, offset + 46, offset + 46 + length)).into_owned()
}

/// Every entry name in the archive's central directory, in directory order.
pub fn list_zip_entries(buffer: &[u8]) -> Result<Vec<String>, Error> {
    let Some(end) = end_of_directory(buffer)? else {
        return Ok(Vec::new());
    };
    let mut names = Vec::new();
    let entry_count = u16_at(buffer, end + 10)?;
    let mut offset = u64::from(u32_at(buffer, end + 16)?);
    for _ in 0..entry_count {
        if offset + 46 > buffer.len() as u64 {
            break;
        }
        if u32_at(buffer, offset)? != SIGNATURE_CENTRAL_FILE {
            break;
        }
        let name_length = u16_at(buffer, offset + 28)?;
        let extra_length = u16_at(buffer, offset + 30)?;
        let comment_length = u16_at(buffer, offset + 32)?;
        names.push(name_at(buffer, offset, name_length));
        offset += 46 + name_length + extra_length + comment_length;
    }
    Ok(names)
}

/// The raw bytes of one entry, or `None` when the archive does not hold it.
pub fn read_zip_entry(buffer: &[u8], entry_name: &str) -> Result<Option<Vec<u8>>, Error> {
    let Some(end) = end_of_directory(buffer)? else {
        return Ok(None);
    };
    let entry_count = u16_at(buffer, end + 10)?;
    let mut offset = u64::from(u32_at(buffer, end + 16)?);

    for _ in 0..entry_count {
        if offset + 46 > buffer.len() as u64 {
            return Ok(None);
        }
        if u32_at(buffer, offset)? != SIGNATURE_CENTRAL_FILE {
            return Ok(None);
        }

        let method = u16_at(buffer, offset + 10)?;
        let compressed_size = u64::from(u32_at(buffer, offset + 20)?);
        let name_length = u16_at(buffer, offset + 28)?;
        let extra_length = u16_at(buffer, offset + 30)?;
        let comment_length = u16_at(buffer, offset + 32)?;
        let local_offset = u64::from(u32_at(buffer, offset + 42)?);

        if name_at(buffer, offset, name_length) == entry_name {
            // The local header repeats the name and extra fields with its own lengths.
            let local_name_length = u16_at(buffer, local_offset + 26)?;
            let local_extra_length = u16_at(buffer, local_offset + 28)?;
            let data_start = local_offset + 30 + local_name_length + local_extra_length;
            let data = subarray(buffer, data_start, data_start + compressed_size);
            // 0 = stored, 8 = deflate. A .docx uses one of the two.
            if method == 0 {
                return Ok(Some(data.to_vec()));
            }
            return zlib::decompress(data, RAW)
                .map(Some)
                .map_err(|why| Error::Document(format!("Error: {why}")));
        }

        offset += 46 + name_length + extra_length + comment_length;
    }
    Ok(None)
}

/// Readable text from Word's document body. Paragraphs become lines and tabs stay tabs;
/// everything else in the markup is dropped.
pub fn docx_to_text(buffer: &[u8]) -> Result<Option<String>, Error> {
    let Ok(Some(xml)) = read_zip_entry(buffer, "word/document.xml") else {
        return Ok(None);
    };
    let text = replace_all(
        String::from_utf8_lossy(&xml).into_owned(),
        &[
            // A paragraph or line break ends a line.
            (r"<w:p\b[^>]*\/>", "\n"),
            (r"<\/w:p>", "\n"),
            (r"<w:br\b[^>]*\/?>", "\n"),
            (r"<w:tab\b[^>]*\/?>", "\t"),
            // Everything else is markup.
            (r"<[^>]+>", ""),
            // XML entities, ampersand last so it cannot re-form the others.
            ("&lt;", "<"),
            ("&gt;", ">"),
            ("&quot;", "\""),
            ("&apos;", "'"),
            ("&amp;", "&"),
            (r"\n{3,}", "\n\n"),
        ],
    )?;
    Ok(Some(sb_js::trim(&text).to_owned()))
}

/// `.replace(/source/gu, replacement)` for each pair in turn.
pub(super) fn replace_all(mut text: String, pairs: &[(&str, &str)]) -> Result<String, Error> {
    for (source, replacement) in pairs {
        text = regex(source, "gu")?
            .replace(&text, replacement)
            .map_err(thrown)?;
    }
    Ok(text)
}

pub(super) fn regex(source: &str, flags: &str) -> Result<sb_js::Regex, Error> {
    sb_js::Regex::new(source, flags).map_err(thrown)
}

pub(super) fn thrown(error: sb_js::JsError) -> Error {
    let name = match error.kind {
        sb_js::ErrorKind::RangeError => "RangeError",
        sb_js::ErrorKind::TypeError => "TypeError",
        sb_js::ErrorKind::SyntaxError => "SyntaxError",
    };
    Error::Document(format!("{name}: {}", error.message))
}
