//! What a PNG on disk holds: its pixels, or the size of its compressed data.

use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flate2::{Decompress, FlushDecompress, Status};

use crate::text::join;

/// The fallback reading, for a PNG whose pixels this file cannot decode: do its compressed IDAT
/// bytes fit within what a flat shape of the same size costs? Deflate stores a run of identical
/// pixels as back-references, so a flat shape pays for where its colour changes, not for its
/// area.
pub const PLACEHOLDER_BYTES_PER_PIXEL: f64 = 0.1;
/// Bytes a flat shape may spend per pixel of width + height.
pub const PLACEHOLDER_BYTES_PER_OUTLINE: f64 = 4.0;

/// The rule, in words, for every message that names a placeholder-grade sprite.
pub const PLACEHOLDER_GRADE_RULE: &str =
    "at most 12 distinct colours and edges only along outlines";

const PNG_DECODE_MAX_PIXELS: u64 = 4_194_304;
/// Distinct colours at or below which an image is flat shapes.
const PLACEHOLDER_MAX_COLOURS: usize = 12;
/// Share of sampled pixels whose right or lower neighbour differs.
const PLACEHOLDER_MAX_EDGE_SHARE: f64 = 0.2;

const SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PngDimensions {
    pub width: u32,
    pub height: u32,
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(four.try_into().ok()?))
}

/// Width and height from a PNG's IHDR, or `None` for anything that is not a readable PNG.
pub fn read_png_dimensions(bytes: &[u8]) -> Option<PngDimensions> {
    if bytes.len() < 24 || !bytes.starts_with(&SIGNATURE) {
        return None;
    }
    let width = be32(bytes, 16)?;
    let height = be32(bytes, 20)?;
    (width > 0 && height > 0).then_some(PngDimensions { width, height })
}

/// Paths ordered by mtime, newest first; unreadable ones last.
pub(crate) fn newest_first(project_root: &str, rels: &[String]) -> Vec<String> {
    let mut stamped: Vec<(&String, f64)> = rels
        .iter()
        .map(|rel| (rel, modified_ms(&join(&[project_root, rel]))))
        .collect();
    stamped.sort_by(|a, b| b.1.total_cmp(&a.1));
    stamped.into_iter().map(|(rel, _)| rel.clone()).collect()
}

/// `statSync(path).mtimeMs`, and 0 where that throws.
fn modified_ms(path: &str) -> f64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map_or(0.0, epoch_ms)
}

/// Milliseconds since 1970 as Node makes them of a file time's whole seconds and nanoseconds.
fn epoch_ms(time: SystemTime) -> f64 {
    let ms = |d: Duration| d.as_secs() as f64 * 1000.0 + f64::from(d.subsec_nanos()) / 1e6;
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => ms(after),
        Err(before) => -ms(before.duration()),
    }
}

/// One chunk's declared length, its type and where its data starts.
fn chunk(bytes: &[u8], at: u64) -> Option<(u64, [u8; 4], usize)> {
    let start = usize::try_from(at).ok()?;
    let len = u64::from(be32(bytes, start)?);
    let kind = bytes.get(start + 4..start + 8)?.try_into().ok()?;
    Some((len, kind, start + 8))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PngImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// `inflateSync(data, { maxOutputLength })`: `None` where it throws.
fn inflate(data: &[u8], max: usize) -> Option<Vec<u8>> {
    let mut decoder = Decompress::new(true);
    let mut out = Vec::new();
    loop {
        if out.len() == out.capacity() {
            out.reserve((max + 1 - out.len()).min(1 << 16));
        }
        let consumed = usize::try_from(decoder.total_in()).ok()?;
        let produced = out.len();
        let status = decoder
            .decompress_vec(data.get(consumed..)?, &mut out, FlushDecompress::None)
            .ok()?;
        if out.len() > max {
            return None;
        }
        if status == Status::StreamEnd {
            return Some(out);
        }
        if out.len() == produced && usize::try_from(decoder.total_in()).ok()? == consumed {
            return None;
        }
    }
}

/// Decode an 8-bit, non-interlaced PNG (grey, RGB, palette, grey+alpha, RGBA; 16-bit takes the
/// high byte) to RGBA. `None` for anything else, or anything larger than the decode budget.
pub fn decode_png_rgba(bytes: &[u8]) -> Option<PngImage> {
    let dims = read_png_dimensions(bytes)?;
    let (width, height) = (u64::from(dims.width), u64::from(dims.height));
    if width.saturating_mul(height) > PNG_DECODE_MAX_PIXELS {
        return None;
    }
    let bit_depth = bytes.get(24).copied();
    let color_type = bytes.get(25).copied();
    if bytes.get(28) != Some(&0) || !matches!(bit_depth, Some(8 | 16)) {
        return None;
    }
    let channels: usize = match color_type? {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return None,
    };
    let mut idat = Vec::new();
    let mut palette: Option<&[u8]> = None;
    let mut trns: Option<&[u8]> = None;
    let mut at = 8_u64;
    while at + 8 <= bytes.len() as u64 {
        let (len, kind, start) = chunk(bytes, at)?;
        let end = start
            .saturating_add(usize::try_from(len).unwrap_or(usize::MAX))
            .min(bytes.len());
        let data = bytes.get(start..end)?;
        match &kind {
            b"IDAT" => idat.extend_from_slice(data),
            b"PLTE" => palette = Some(data),
            b"tRNS" => trns = Some(data),
            b"IEND" => break,
            _ => {}
        }
        at += 12 + len;
    }
    let bytes_per_sample = usize::from(bit_depth? / 8);
    let bpp = channels * bytes_per_sample;
    let width = usize::try_from(dims.width).ok()?;
    let height = usize::try_from(dims.height).ok()?;
    let stride = width * bpp;
    // Bounded by what the header says the image holds.
    let raw = inflate(&idat, (stride + 1) * height + 1)?;
    if raw.len() < (stride + 1) * height {
        return None;
    }
    let mut rgba = vec![0_u8; width * height * 4];
    let mut prev = vec![0_u8; stride];
    let mut cur = vec![0_u8; stride];
    for (y, row) in raw.chunks_exact(stride + 1).take(height).enumerate() {
        let (&filter, scan) = row.split_first()?;
        for (x, &byte) in scan.iter().enumerate() {
            let left = |line: &[u8]| {
                x.checked_sub(bpp)
                    .and_then(|i| line.get(i))
                    .copied()
                    .unwrap_or(0)
            };
            let a = i32::from(left(&cur));
            let b = i32::from(prev.get(x).copied().unwrap_or(0));
            let c = i32::from(left(&prev));
            let add = match filter {
                1 => a,
                2 => b,
                3 => (a + b) >> 1,
                4 => {
                    let pp = a + b - c;
                    let (pa, pb, pc) = ((pp - a).abs(), (pp - b).abs(), (pp - c).abs());
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
                _ => 0,
            };
            *cur.get_mut(x)? = ((i32::from(byte) + add) & 0xff) as u8;
        }
        let pixels = rgba.get_mut(y * width * 4..(y + 1) * width * 4)?;
        for (pixel, source) in pixels
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(cur.chunks_exact(bpp))
        {
            let sample = |k: usize| source.get(k * bytes_per_sample).copied().unwrap_or(0);
            let value = match color_type? {
                6 => [sample(0), sample(1), sample(2), sample(3)],
                2 => [sample(0), sample(1), sample(2), 255],
                0 => [sample(0), sample(0), sample(0), 255],
                4 => [sample(0), sample(0), sample(0), sample(1)],
                _ => {
                    let index = usize::from(*source.first()?);
                    let colour = |k: usize| {
                        palette
                            .and_then(|p| p.get(index * 3 + k))
                            .copied()
                            .unwrap_or(0)
                    };
                    let alpha = trns.and_then(|t| t.get(index)).copied().unwrap_or(255);
                    [colour(0), colour(1), colour(2), alpha]
                }
            };
            pixel.copy_from_slice(&value);
        }
        prev.copy_from_slice(&cur);
    }
    Some(PngImage {
        width: dims.width,
        height: dims.height,
        rgba,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PngContent {
    pub colours: usize,
    pub edge_share: f64,
    pub opaque_share: f64,
}

/// What the PIXELS say, sampled on a ≤64×64 grid: a placeholder is a flat shape, a handful of
/// colours and edges only along its outlines.
pub fn measure_png_content(bytes: &[u8]) -> Option<PngContent> {
    let image = decode_png_rgba(bytes)?;
    let width = usize::try_from(image.width).ok()?;
    let height = usize::try_from(image.height).ok()?;
    let step = width.max(height).div_ceil(64).max(1);
    // -1 is every transparent pixel.
    let key = |x: usize, y: usize| -> i32 {
        let o = (y * width + x) * 4;
        match image.rgba.get(o..o + 4) {
            Some(&[r, g, b, a]) if a >= 16 => {
                (i32::from(r >> 4) << 12)
                    | (i32::from(g >> 4) << 8)
                    | (i32::from(b >> 4) << 4)
                    | i32::from(a >> 4)
            }
            _ => -1,
        }
    };
    let mut colours = HashSet::new();
    let (mut sampled, mut edges, mut opaque) = (0_u32, 0_u32, 0_u32);
    for y in (0..height).step_by(step) {
        for x in (0..width).step_by(step) {
            let k = key(x, y);
            colours.insert(k);
            sampled += 1;
            if k != -1 {
                opaque += 1;
            }
            // The NEXT grid sample, not the adjacent pixel.
            let right = if x + step < width {
                key(x + step, y)
            } else {
                k
            };
            let down = if y + step < height {
                key(x, y + step)
            } else {
                k
            };
            if right != k || down != k {
                edges += 1;
            }
        }
    }
    let share = |n: u32| {
        if sampled == 0 {
            0.0
        } else {
            f64::from(n) / f64::from(sampled)
        }
    };
    Some(PngContent {
        colours: colours.len(),
        edge_share: share(edges),
        opaque_share: share(opaque),
    })
}

/// Do this PNG's declared chunk lengths stay inside the file it came in?
pub fn png_chunks_fit(bytes: &[u8]) -> bool {
    let length = bytes.len() as u64;
    if length < 12 {
        return false;
    }
    let mut at = 8_u64;
    let mut saw_idat = false;
    while at + 12 <= length {
        let Some((len, kind, _)) = chunk(bytes, at) else {
            return false;
        };
        // 12 = length + type + CRC around the data itself.
        if at + 12 + len > length {
            return false;
        }
        match &kind {
            b"IDAT" => saw_idat = true,
            b"IEND" => return saw_idat,
            _ => {}
        }
        at += 12 + len;
    }
    false // ran off the end without an IEND
}

/// The bytes inside IDAT only: metadata chunks are not image content.
fn png_idat_bytes(bytes: &[u8]) -> u64 {
    let mut at = 8_u64;
    let mut total = 0;
    let mut found = false;
    while at + 8 <= bytes.len() as u64 {
        let Some((len, kind, _)) = chunk(bytes, at) else {
            break;
        };
        if &kind == b"IDAT" {
            total += len;
            found = true;
        }
        if &kind == b"IEND" {
            break;
        }
        at += 12 + len;
    }
    // No IDAT chunk at all: the whole file is the only measure there is.
    if found { total } else { bytes.len() as u64 }
}

/// What a PNG on disk actually is. THREE states: unreadable is not art.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PngGrade {
    Placeholder,
    Art,
    Invalid,
}

impl PngGrade {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Placeholder => "placeholder",
            Self::Art => "art",
            Self::Invalid => "invalid",
        }
    }
}

/// The grade of these BYTES, whatever the file holding them is called.
pub fn classify_png_bytes(bytes: &[u8]) -> PngGrade {
    let Some(dims) = read_png_dimensions(bytes) else {
        return PngGrade::Invalid;
    };
    // A HEADER IS NOT A FILE.
    if !png_chunks_fit(bytes) {
        return PngGrade::Invalid;
    }
    let placeholder = match measure_png_content(bytes) {
        Some(content) => {
            content.colours <= PLACEHOLDER_MAX_COLOURS
                && content.edge_share <= PLACEHOLDER_MAX_EDGE_SHARE
        }
        None => {
            let (width, height) = (f64::from(dims.width), f64::from(dims.height));
            let budget = PLACEHOLDER_BYTES_PER_PIXEL * width * height
                + PLACEHOLDER_BYTES_PER_OUTLINE * (width + height);
            #[allow(clippy::cast_precision_loss)] // a file's size
            {
                (png_idat_bytes(bytes) as f64) < budget
            }
        }
    };
    if placeholder {
        PngGrade::Placeholder
    } else {
        PngGrade::Art
    }
}

pub fn classify_png(abs_path: &str) -> PngGrade {
    if !re!(r"\.png$", "iu").test(abs_path).unwrap_or(false) {
        return PngGrade::Invalid;
    }
    std::fs::read(abs_path).map_or(PngGrade::Invalid, |bytes| classify_png_bytes(&bytes))
}

pub fn is_placeholder_grade_png(abs_path: &str) -> bool {
    classify_png(abs_path) == PngGrade::Placeholder
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_times_a_hundred_nanoseconds_apart_keep_their_order() {
        let at = |nanos| epoch_ms(UNIX_EPOCH + Duration::new(1_700_000_000, nanos));
        assert!(at(100_000_100) < at(100_000_200));
        assert!((epoch_ms(UNIX_EPOCH - Duration::from_millis(1500)) + 1500.0).abs() < f64::EPSILON);
    }
}
