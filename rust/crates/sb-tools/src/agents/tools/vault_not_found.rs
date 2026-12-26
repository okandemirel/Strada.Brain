//! `agents/tools/vault-not-found.ts`: a miss the caller can act on.

use sb_js::JsString;

use super::js::{join, join_with};

/// Names the registered ids, so that a dead end becomes one correction.
pub fn vault_not_found(requested: &JsString, registered: &[String]) -> JsString {
    let head = JsString::from("vault not found: ");
    if registered.is_empty() {
        return join(&[&head, requested, &JsString::from(" (none registered)")]);
    }
    let ids: Vec<JsString> = registered.iter().map(|id| id.as_str().into()).collect();
    join(&[
        &head,
        requested,
        &JsString::from(" — registered: "),
        &join_with(&ids, ", "),
    ])
}
