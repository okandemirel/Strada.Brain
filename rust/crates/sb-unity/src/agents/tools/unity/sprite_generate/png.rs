//! PNG encoder (RGBA8, filter-0 scanlines).

use super::super::deflate::deflate_level_9;
use super::super::png_chunk::png_chunk;

#[derive(Debug, thiserror::Error)]
#[error("RGBA buffer size mismatch: got {got}, want {want}")]
pub struct RgbaSizeMismatch {
    pub got: usize,
    pub want: u64,
}

/// # Errors
///
/// The buffer is not `width * height * 4` bytes.
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, RgbaSizeMismatch> {
    let want = u64::from(width) * u64::from(height) * 4;
    if rgba.len() as u64 != want {
        return Err(RgbaSizeMismatch {
            got: rgba.len(),
            want,
        });
    }
    let mut ihdr = [0_u8; 13];
    ihdr[..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // colour type RGBA

    // compression (10), filter (11), interlace (12) stay 0
    let row = width as usize * 4;
    let mut raw = Vec::with_capacity(height as usize * (1 + row));
    for y in 0..height as usize {
        raw.push(0); // filter: none
        raw.extend_from_slice(&rgba[y * row..(y + 1) * row]);
    }
    Ok([
        &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a][..],
        &png_chunk("IHDR", &ihdr),
        &png_chunk("IDAT", &deflate_level_9(&raw)),
        &png_chunk("IEND", &[]),
    ]
    .concat())
}
