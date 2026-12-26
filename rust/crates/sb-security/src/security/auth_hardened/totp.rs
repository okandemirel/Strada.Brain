//! Base32 and the RFC 6238 code of one time step.

use openssl::hash::MessageDigest;
use sb_js::number::number_to_string;

use super::hmac;
use crate::Error;

pub(super) const TOTP_STEP_SECONDS: f64 = 30.0;
pub(super) const TOTP_WINDOW_STEPS: i32 = 1;
const TOTP_DIGITS: usize = 6;
const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

fn letter(index: u32) -> char {
    char::from(
        BASE32_ALPHABET
            .get(index as usize & 31)
            .copied()
            .unwrap_or(b'A'),
    )
}

pub(super) fn encode_base32(buffer: &[u8]) -> String {
    let mut bits = 0_u32;
    let mut value = 0_u32;
    let mut output = String::new();

    for &byte in buffer {
        value = (value << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            output.push(letter(value >> (bits - 5)));
            bits -= 5;
        }
    }

    if bits > 0 {
        output.push(letter(value << (5 - bits)));
    }

    output
}

fn decode_base32(secret: &str) -> Option<Vec<u8>> {
    let kept: String = secret
        .chars()
        .filter(|&c| !(sb_js::is_js_space(c) || c == '=' || c == '-'))
        .collect();
    let normalized = sb_js::to_upper_case(&kept);
    if normalized.is_empty()
        || !normalized
            .bytes()
            .all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b))
    {
        return None;
    }

    let mut bits = 0_u32;
    let mut value = 0_u32;
    let mut bytes = Vec::new();

    for c in normalized.bytes() {
        let index = BASE32_ALPHABET.iter().position(|&a| a == c)?;
        value = (value << 5) | index as u32;
        bits += 5;

        if bits >= 8 {
            bytes.push((value >> (bits - 8)) as u8);
            bits -= 8;
        }
    }

    Some(bytes)
}

/// The counter as `writeBigUInt64BE(BigInt(counter))` takes it, or what that throws.
fn counter_bytes(counter: f64) -> Result<[u8; 8], Error> {
    if !counter.is_finite() {
        return Err(Error::Range(format!(
            "The number {} cannot be converted to a BigInt because it is not an integer",
            number_to_string(counter)
        )));
    }
    if !(0.0..18_446_744_073_709_551_616.0).contains(&counter) {
        return Err(Error::Range(format!(
            "The value of \"value\" is out of range. It must be >= 0n and < 2n ** 64n. Received {}",
            bigint_received(counter)
        )));
    }
    Ok((counter as u64).to_be_bytes())
}

/// How Node writes the `bigint` it refuses: in groups of three past 2^32.
fn bigint_received(value: f64) -> String {
    let digits = format!("{:.0}", value.abs());
    let sign = if value < 0.0 { "-" } else { "" };
    if value.abs() <= 4_294_967_296.0 {
        return format!("{sign}{digits}n");
    }
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.chars().count() - i) % 3 == 0 {
            grouped.push('_');
        }
        grouped.push(c);
    }
    format!("{sign}{grouped}n")
}

pub(super) fn generate_totp_code(secret: &str, timestamp_ms: f64) -> Result<Option<String>, Error> {
    let Some(secret_bytes) = decode_base32(secret).filter(|bytes| !bytes.is_empty()) else {
        return Ok(None);
    };

    let counter = (timestamp_ms / 1000.0 / TOTP_STEP_SECONDS).floor();
    let counter_buffer = counter_bytes(counter)?;

    let digest = hmac(MessageDigest::sha1(), &secret_bytes, &counter_buffer)?;
    let offset = usize::from(digest.last().copied().unwrap_or(0) & 0x0f);
    let word = digest
        .get(offset..offset + 4)
        .and_then(|w| <[u8; 4]>::try_from(w).ok())
        .map_or(0, u32::from_be_bytes);
    let binary = word & 0x7fff_ffff;

    Ok(Some(format!(
        "{:0width$}",
        binary % 10_u32.pow(TOTP_DIGITS as u32),
        width = TOTP_DIGITS
    )))
}
