//! `PasswordHasher`: scrypt with a random salt.

use openssl::pkcs5::scrypt;
use sb_rt::Task;

use super::hex;
use crate::Error;
use crate::security::entropy::random_bytes;

const SALT_LENGTH: usize = 32;

fn derive(password: &str, salt: &[u8]) -> Result<[u8; 64], Error> {
    let mut key = [0_u8; 64];
    scrypt(
        password.as_bytes(),
        salt,
        32768,
        8,
        1,
        64 * 1024 * 1024,
        &mut key,
    )?;
    Ok(key)
}

/// `Buffer.from(text, "hex")`: up to the first pair that is not two hex digits.
fn hex_prefix(text: &str) -> Vec<u8> {
    let digit = |unit: u16| char::from_u32(u32::from(unit)).and_then(|c| c.to_digit(16));
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut out = Vec::new();
    for [high, low] in units.as_chunks::<2>().0 {
        let (Some(high), Some(low)) = (digit(*high), digit(*low)) else {
            break;
        };
        out.push((high * 16 + low) as u8);
    }
    out
}

/// What an `async` function that awaits nothing returns: settled at the call.
fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PasswordHasher;

impl PasswordHasher {
    /// Hash a password with salt using scrypt.
    pub fn hash(&self, password: &str) -> Task<Result<String, Error>> {
        settled(random_bytes(SALT_LENGTH).and_then(|salt| {
            let derived = derive(password, &salt)?;
            Ok(format!("scrypt:{}:{}", hex(&salt), hex(&derived)))
        }))
    }

    /// Verify a password against a hash.
    pub fn verify(&self, password: &str, stored_hash: &str) -> Task<Result<bool, Error>> {
        settled(verify_now(password, stored_hash))
    }
}

fn verify_now(password: &str, stored_hash: &str) -> Result<bool, Error> {
    let mut parts = stored_hash.split(':');
    let (algo, salt_hex, hash_hex) = (parts.next(), parts.next(), parts.next());
    let (Some("scrypt"), Some(salt_hex), Some(hash_hex)) = (algo, salt_hex, hash_hex) else {
        return Ok(false);
    };
    if salt_hex.is_empty() || hash_hex.is_empty() {
        return Ok(false);
    }
    let derived = derive(password, &hex_prefix(salt_hex))?;
    let expected = hex_prefix(hash_hex);
    if derived.len() != expected.len() {
        return Err(Error::Range(
            "Input buffers must have the same byte length".to_owned(),
        ));
    }
    Ok(openssl::memcmp::eq(&derived, &expected))
}
