//! The query a vault was handed, as `JSON.stringify` writes it.

use sb_contracts::vault::vault_interface::VaultQuery;
use sb_js::json::{self, Object, Value};

/// `JSON.stringify(q)`.
pub fn described(q: &VaultQuery) -> String {
    let texts = |all: &[sb_js::JsString]| {
        Value::Array(all.iter().map(|t| Value::from(t.clone())).collect())
    };
    let mut out = Object::new();
    out.insert("text", Value::from(q.text.clone()));
    out.insert("topK", Value::Number(q.top_k.unwrap()));
    if let Some(budget) = q.budget_tokens {
        out.insert("budgetTokens", Value::Number(budget));
    }
    if let Some(langs) = &q.lang_filter {
        out.insert("langFilter", texts(langs));
    }
    if let Some(glob) = &q.path_glob {
        out.insert("pathGlob", Value::from(glob.clone()));
    }
    if let Some(files) = &q.focus_files {
        out.insert("focusFiles", texts(files));
    }
    json::stringify(&Value::Object(out)).unwrap()
}
