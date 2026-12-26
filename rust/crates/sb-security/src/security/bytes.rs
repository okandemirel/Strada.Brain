//! What `Buffer` and `createHmac` do for `auth-hardened.ts` and `communication.ts`.

use openssl::hash::MessageDigest;
use openssl::pkey::PKey;
use openssl::sign::Signer;

use crate::Error;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const URL_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn encode(bytes: &[u8], alphabet: &[u8; 64], pad: bool) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let mut word = [0_u8; 3];
        word.iter_mut()
            .zip(chunk)
            .for_each(|(to, from)| *to = *from);
        let [a, b, c] = word;
        let bits = (u32::from(a) << 16) | (u32::from(b) << 8) | u32::from(c);
        for i in 0..4 {
            if i <= chunk.len() {
                let sextet = (bits >> (18 - 6 * i)) & 63;
                out.extend(alphabet.get(sextet as usize).map(|&b| char::from(b)));
            } else if pad {
                out.push('=');
            }
        }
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

/// `Buffer.from(text, "base64url")`: either alphabet counts, anything else is skipped, and the
/// first `=` ends the text.
pub(crate) fn base64_decode(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut bits, mut held) = (0_u32, 0_u32);
    for unit in text.encode_utf16() {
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

/// `createHmac(digest, key).update(message).digest()`.
pub(crate) fn hmac(digest: MessageDigest, key: &[u8], message: &[u8]) -> Result<Vec<u8>, Error> {
    let key = PKey::hmac(key)?;
    let mut signer = Signer::new(digest, &key)?;
    signer.update(message)?;
    Ok(signer.sign_to_vec()?)
}
