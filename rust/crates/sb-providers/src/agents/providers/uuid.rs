//! `crypto.randomUUID()`.

use sb_contracts::AppError;

pub(crate) fn random_uuid() -> Result<String, AppError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| AppError::new(e.to_string()))?;
    Ok(sb_js::uuid_v4(bytes))
}
