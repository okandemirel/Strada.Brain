//! `dotenv.parse` of dotenv 16.6.1, which is what the runtime loads `.env` with.

use std::io::Write;

use sb_js::json::{Object, Value};
use sb_js::{JsError, Regex};

const LINE: &str = r#"(?:^|^)\s*(?:export\s+)?([\w.-]+)(?:\s*=\s*?|:\s+?)(\s*'(?:\\'|[^'])*'|\s*"(?:\\"|[^"])*"|\s*`(?:\\`|[^`])*`|[^#\r\n]+)?\s*(?:#.*)?(?:$|$)"#;

/// The keys and values of a `.env` text, listed as a JavaScript object lists them. An error is
/// V8's, when the pattern runs out of backtracking stack.
pub fn parse(source: &str) -> Result<Object, JsError> {
    let text = source.replace("\r\n", "\n").replace('\r', "\n");
    let unquote = r#"^(['"`])([\s\S]*)\1$"#;
    let mut unquote = Regex::new(unquote, "mg")?;
    let mut out = Object::new();
    for found in Regex::new(LINE, "mg")?.match_all(&text)? {
        let mut groups = found.groups.into_iter().skip(1);
        let Some(key) = groups.next().flatten() else {
            continue;
        };
        let value = groups.next().flatten().unwrap_or_default();
        let value = sb_js::trim(&value);
        let quote = value.chars().next();
        let mut value = unquote.replace(value, "$2")?;
        if quote == Some('"') {
            value = value.replace("\\n", "\n").replace("\\r", "\r");
        }
        // Assigning a string to `obj.__proto__` sets nothing.
        if key != "__proto__" {
            out.insert(key, Value::from(value));
        }
    }
    Ok(out)
}

/// `dotenv.config` with `DOTENV_KEY` set reads an encrypted `.env.vault` in place of the `.env`.
/// That file is not decrypted here, so the run stops rather than read the `.env` instead.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "DOTENV_KEY is set and {0} exists: the encrypted .env.vault is not supported. Unset \
     DOTENV_KEY or remove that file."
)]
pub struct EncryptedVault(pub String);

/// What `dotenv.config({ path })` asks before it reads `path`, with the process' `DOTENV_KEY`.
/// A key without a vault is said on stdout and the `.env` is read.
pub fn check_vault(path: &str, dotenv_key: Option<&str>) -> Result<(), EncryptedVault> {
    if dotenv_key.is_none_or(str::is_empty) {
        return Ok(());
    }
    let vault = match path {
        "" => ".env.vault".to_owned(),
        p if p.ends_with(".vault") => p.to_owned(),
        p => format!("{p}.vault"),
    };
    if std::fs::metadata(&vault).is_ok() {
        return Err(EncryptedVault(vault));
    }
    let _ = writeln!(
        std::io::stdout(),
        "[dotenv@16.6.1][WARN] You set DOTENV_KEY but you are missing a .env.vault file at \
         null. Did you forget to build it?"
    );
    Ok(())
}
