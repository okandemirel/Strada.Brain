//! `MfaManager`: TOTP secrets, backup codes and the limit on attempts.

use std::collections::{HashMap, HashSet};

use super::hex;
use super::totp::{TOTP_STEP_SECONDS, TOTP_WINDOW_STEPS, encode_base32, generate_totp_code};
use crate::Error;
use crate::security::entropy::{now, random_bytes};

const MAX_ATTEMPTS: f64 = 5.0;
const WINDOW_MS: f64 = 5.0 * 60.0 * 1000.0;

#[derive(Clone, Copy, Debug)]
struct Attempts {
    count: f64,
    reset_time: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MfaVerifyResult {
    pub success: bool,
    pub error: Option<&'static str>,
    pub remaining_attempts: Option<f64>,
}

const PASSED: MfaVerifyResult = MfaVerifyResult {
    success: true,
    error: None,
    remaining_attempts: None,
};

#[derive(Debug, Default)]
pub struct MfaManager {
    backup_codes: HashMap<String, HashSet<String>>,
    verify_attempts: HashMap<String, Attempts>,
}

impl MfaManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Generate a base32 TOTP secret compatible with authenticator apps.
    pub fn generate_secret(&self) -> Result<String, Error> {
        Ok(encode_base32(&random_bytes(20)?))
    }

    /// Generate backup codes.
    pub fn generate_backup_codes(&mut self, user_id: &str) -> Result<Vec<String>, Error> {
        let mut codes = Vec::new();
        for _ in 0..10 {
            codes.push(hex(&random_bytes(4)?).to_ascii_uppercase());
        }
        self.backup_codes
            .insert(user_id.to_owned(), codes.iter().cloned().collect());
        Ok(codes)
    }

    /// Verify a 6-digit TOTP code using RFC 6238 semantics with a small clock skew window.
    pub fn verify_totp(&self, secret: &str, code: &str) -> Result<bool, Error> {
        let normalized = sb_js::trim(code);
        if sb_js::len16(normalized) != 6 || !normalized.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(false);
        }

        let candidate = normalized.as_bytes();
        let now = now();

        for step_offset in -TOTP_WINDOW_STEPS..=TOTP_WINDOW_STEPS {
            let at = now + f64::from(step_offset) * TOTP_STEP_SECONDS * 1000.0;
            let Some(generated) = generate_totp_code(secret, at)? else {
                return Ok(false);
            };

            let expected = generated.as_bytes();
            if expected.len() == candidate.len() && openssl::memcmp::eq(expected, candidate) {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Verify an MFA code with rate limiting.
    pub fn verify_mfa(
        &mut self,
        user_id: &str,
        secret: &str,
        code: &str,
    ) -> Result<MfaVerifyResult, Error> {
        // SEC-14: a record whose window has passed starts a new window.
        let mut attempts = self.verify_attempts.get(user_id).copied();
        let now = now();
        if attempts.is_some_and(|a| now >= a.reset_time) {
            self.verify_attempts.remove(user_id);
            attempts = None;
        }

        if attempts.is_some_and(|a| a.count >= MAX_ATTEMPTS) {
            return Ok(MfaVerifyResult {
                success: false,
                error: Some("Too many attempts. Please try again later."),
                remaining_attempts: Some(0.0),
            });
        }

        // A backup code is used once.
        if self
            .backup_codes
            .get_mut(user_id)
            .is_some_and(|codes| codes.remove(code))
        {
            self.reset_attempts(user_id);
            return Ok(PASSED);
        }

        if !self.verify_totp(secret, code)? {
            let mut current = attempts.unwrap_or(Attempts {
                count: 0.0,
                reset_time: now + WINDOW_MS,
            });
            current.count += 1.0;
            self.verify_attempts.insert(user_id.to_owned(), current);

            return Ok(MfaVerifyResult {
                success: false,
                error: Some("Invalid code"),
                remaining_attempts: Some(MAX_ATTEMPTS - current.count),
            });
        }

        self.reset_attempts(user_id);
        Ok(PASSED)
    }

    fn reset_attempts(&mut self, user_id: &str) {
        self.verify_attempts.remove(user_id);
    }
}
