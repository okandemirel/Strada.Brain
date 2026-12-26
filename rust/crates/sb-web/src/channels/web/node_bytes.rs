//! What the files of this crate take from Node's `Buffer` and `crypto`.

use sha2::{Digest, Sha256};

const URL_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode(bytes: &[u8], alphabet: &[u8; 64], pad: bool) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .zip([16, 8, 0])
            .fold(0_u32, |n, (&b, shift)| n | (u32::from(b) << shift));
        for shift in [18, 12, 6, 0].into_iter().take(chunk.len() + 1) {
            out.extend(
                alphabet
                    .get((n >> shift) as usize & 63)
                    .map(|&c| char::from(c)),
            );
        }
    }
    if pad {
        out.push_str(&"=".repeat((3 - bytes.len() % 3) % 3));
    }
    out
}

/// `buffer.toString("base64url")`.
pub(crate) fn base64url(bytes: &[u8]) -> String {
    encode(bytes, URL_ALPHABET, false)
}

/// `buffer.toString("base64")`.
pub(crate) fn base64(bytes: &[u8]) -> String {
    encode(bytes, ALPHABET, true)
}

/// `Buffer.from(text, "base64")`: the URL alphabet counts too, anything else is skipped, and
/// the first `=` ends the text.
pub(crate) fn base64_decode(text: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut bits, mut held) = (0_u32, 0_u32);
    for &unit in text {
        let sextet = match u8::try_from(unit) {
            Ok(b'=') => break,
            Ok(c @ b'A'..=b'Z') => c - b'A',
            Ok(c @ b'a'..=b'z') => c - b'a' + 26,
            Ok(c @ b'0'..=b'9') => c - b'0' + 52,
            Ok(b'+' | b'-') => 62,
            Ok(b'/' | b'_') => 63,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(sextet);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
        }
    }
    out
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `createHmac("sha256", key).update(message).digest()`.
pub(crate) fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut block = [0_u8; 64];
    if key.len() > block.len() {
        for (slot, byte) in block.iter_mut().zip(Sha256::digest(key)) {
            *slot = byte;
        }
    } else {
        for (slot, byte) in block.iter_mut().zip(key) {
            *slot = *byte;
        }
    }
    let inner = Sha256::new()
        .chain_update(block.map(|b| b ^ 0x36))
        .chain_update(message)
        .finalize();
    Sha256::new()
        .chain_update(block.map(|b| b ^ 0x5c))
        .chain_update(inner)
        .finalize()
        .into()
}

/// `crypto.randomBytes(N)`.
pub(crate) fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0_u8; N];
    // The original throws where the system has no randomness; nothing runs on there either.
    if getrandom::fill(&mut bytes).is_err() {
        std::process::abort();
    }
    bytes
}

/// `crypto.randomUUID()`.
pub(crate) fn random_uuid() -> String {
    let mut bytes = random_bytes::<16>();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let text = hex(&bytes);
    let part = |from: usize, to: usize| text.get(from..to).unwrap_or_default();
    format!(
        "{}-{}-{}-{}-{}",
        part(0, 8),
        part(8, 12),
        part(12, 16),
        part(16, 20),
        part(20, 32)
    )
}

/// The length of a text in bytes, where the original measures a `Buffer`.
#[allow(clippy::needless_as_bytes)]
pub(crate) fn byte_len(text: &str) -> usize {
    text.as_bytes().len()
}
