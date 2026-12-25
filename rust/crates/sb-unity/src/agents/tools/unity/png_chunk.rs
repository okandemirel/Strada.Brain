//! `png-chunk.ts`: one PNG chunk (length, type, data, CRC).

fn crc32(parts: [&[u8]; 2]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for &byte in parts.into_iter().flatten() {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 0 {
                crc >> 1
            } else {
                0xedb8_8320 ^ (crc >> 1)
            };
        }
    }
    !crc
}

/// `kind` is written as Node writes an `"ascii"` string: the low byte of each code point.
#[must_use]
pub fn png_chunk(kind: &str, data: &[u8]) -> Vec<u8> {
    let kind: Vec<u8> = kind.encode_utf16().map(|u| u as u8).collect();
    let mut out = Vec::with_capacity(data.len() + 12);
    // A chunk past 4 GiB does not exist here.
    out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(u32::MAX).to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32([&kind, data]).to_be_bytes());
    out
}
