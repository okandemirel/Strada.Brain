//! `vault/fts-query.ts`: a user's query made into a safe FTS5 `MATCH` expression.

use sb_contracts::AppError;
use sb_js::{JsString, is_js_space};

/// `VaultQueryError`: an invalid query, which a route answers with 400.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct VaultQueryError {
    pub message: String,
    pub code: String,
}

impl VaultQueryError {
    pub const NAME: &'static str = "VaultQueryError";

    pub fn new(message: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: code.into(),
        }
    }
}

impl From<VaultQueryError> for AppError {
    fn from(error: VaultQueryError) -> Self {
        let mut out = AppError::new(error.message);
        out.name = VaultQueryError::NAME.to_owned();
        out.code = Some(error.code);
        out
    }
}

fn is_word(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_space(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(is_js_space)
}

/// `[A-Za-z_$][\w$]*`.
fn is_identifier(units: &[u16]) -> bool {
    let dollar = u16::from(b'$');
    let starts = units.first().is_some_and(|u| {
        u8::try_from(*u).is_ok_and(|b| b.is_ascii_alphabetic() || b == b'_' || b == b'$')
    });
    starts && units.iter().all(|u| is_word(*u) || *u == dollar)
}

/// The special characters and the words `NOT`, `AND`, `OR`, `NEAR` become spaces; then trimmed.
fn strip(q: &JsString) -> Vec<u16> {
    const SPECIAL: &[u8] = b"\"*:()^+-";
    let units: Vec<u16> = q
        .units()
        .iter()
        .map(|u| {
            if u8::try_from(*u).is_ok_and(|b| SPECIAL.contains(&b)) {
                u16::from(b' ')
            } else {
                *u
            }
        })
        .collect();
    let mut out = Vec::with_capacity(units.len());
    for run in units.chunk_by(|a, b| is_word(*a) == is_word(*b)) {
        let keyword = ["NOT", "AND", "OR", "NEAR"]
            .iter()
            .any(|k| k.encode_utf16().eq(run.iter().copied()));
        if keyword {
            out.push(u16::from(b' '));
        } else {
            out.extend_from_slice(run);
        }
    }
    sb_js::trim_units(&out).to_vec()
}

/// `escapeFtsQuery`: each token quoted and joined with `OR`, with the compounds adjacent words
/// could spell, and the whole phrase beside them.
pub fn escape_fts_query(q: &JsString) -> Result<JsString, VaultQueryError> {
    let stripped = strip(q);
    if stripped.is_empty() {
        return Err(VaultQueryError::new(
            "Vault query is empty after sanitization",
            "empty_query",
        ));
    }
    let tokens: Vec<JsString> = stripped
        .split(|u| is_space(*u))
        .filter(|t| !t.is_empty())
        .map(|t| JsString::from_units(t.to_vec()))
        .collect();
    let compounds = compound_variants(&tokens);
    let mut out = JsString::from("(");
    for (at, term) in tokens.iter().chain(&compounds).enumerate() {
        if at > 0 {
            out.push_str(" OR ");
        }
        out.push_str("\"");
        out.push(term);
        out.push_str("\"");
    }
    out.push_str(") OR \"");
    out.push(&JsString::from_units(stripped));
    out.push_str("\"");
    Ok(out)
}

/// The compound identifiers that runs of two to four adjacent tokens could spell.
pub fn compound_variants(tokens: &[JsString]) -> Vec<JsString> {
    let mut out: Vec<JsString> = Vec::new();
    let mut rest = tokens;
    while let Some((first, after)) = rest.split_first() {
        rest = after;
        if !is_identifier(first.units()) {
            continue;
        }
        let mut compound = first.clone();
        for next in after.iter().take(3) {
            if !is_identifier(next.units()) {
                break;
            }
            compound.push(next);
            if !out.contains(&compound) {
                out.push(compound.clone());
            }
        }
    }
    out
}
