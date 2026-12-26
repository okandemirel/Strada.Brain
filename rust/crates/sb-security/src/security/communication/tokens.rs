//! Secure tokens: generation, the hash that is stored and the comparison.

use openssl::sha::sha256;
use sb_js::number::number_to_string;

use crate::Error;
use crate::security::bytes::{base64url, hex};
use crate::security::entropy::random_bytes;

/// The largest size `randomBytes` takes.
const MAX_RANDOM_BYTES: f64 = 2_147_483_647.0;

/// Generate a secure random token; `length` defaults to 32 bytes.
pub fn generate_secure_token(length: Option<f64>) -> Result<String, Error> {
    let length = length.unwrap_or(32.0);
    if !(0.0..=MAX_RANDOM_BYTES).contains(&length) {
        return Err(Error::Range(format!(
            "The value of \"size\" is out of range. It must be >= 0 && <= 2147483647. Received {}",
            received(length)
        )));
    }
    Ok(base64url(&random_bytes(length as usize)?))
}

/// How `ERR_OUT_OF_RANGE` writes the number it refuses: an integer past 2^32 in groups.
fn received(value: f64) -> String {
    let text = number_to_string(value);
    if value.fract() != 0.0 || value.abs() <= 4_294_967_296.0 || text.contains('e') {
        return text;
    }
    let (sign, digits) = match text.strip_prefix('-') {
        Some(digits) => ("-", digits),
        None => ("", text.as_str()),
    };
    let count = digits.chars().count();
    let mut out = sign.to_owned();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (count - i) % 3 == 0 {
            out.push('_');
        }
        out.push(c);
    }
    out
}

/// Hash a token for storage.
pub fn hash_token(token: &str) -> String {
    hex(&sha256(token.as_bytes()))
}

/// Compare tokens in constant time.
pub fn compare_tokens(token1: &str, token2: &str) -> bool {
    let (one, two) = (token1.as_bytes(), token2.as_bytes());
    one.len() == two.len() && openssl::memcmp::eq(one, two)
}
