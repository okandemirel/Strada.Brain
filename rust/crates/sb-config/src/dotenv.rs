//! `dotenv.parse` of dotenv 16.6.1, which is what the runtime loads `.env` with.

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
