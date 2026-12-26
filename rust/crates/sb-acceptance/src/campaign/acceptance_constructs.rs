//! `campaign/acceptance-constructs.ts`: which framework construct a row is implemented with,
//! read from the check the system itself wrote.
//!
//! What a check names is what the row's behaviour went through: a `global::Strada.Core.…` or
//! `global::Strada.Modules.…` type, or the game's own type resolved through the harness's
//! `Service<T>()`, recorded as `Strada.Core.DI:<type>`.

use std::collections::BTreeSet;

use sb_js::{JsError, JsString};

use crate::campaign::scope_types::AcceptanceCheckBody;

/// How a resolved service is written: the construct is the registration.
pub const DI_PREFIX: &str = "Strada.Core.DI:";

/// The framework constructs an acceptance check's parts name, sorted and without repeats. A
/// construct named in `setup` counts exactly as one named in `body`.
pub fn constructs_named_by(parts: &AcceptanceCheckBody) -> Result<Vec<String>, JsError> {
    let present: Vec<&[u16]> = [&parts.setup, &parts.act, &parts.observe, &parts.body]
        .into_iter()
        .filter_map(|p| p.as_ref().map(JsString::units))
        .collect();
    let text = present.join(&u16::from(b'\n'));
    let framework = re!(
        r"global::((?:Strada\.Core|Strada\.Modules)(?:\.[A-Za-z_][A-Za-z0-9_]*)+)",
        "gu"
    );
    let service = re!(r"\bService\s*<\s*global::([A-Za-z_][A-Za-z0-9_.]*)", "gu");
    // Every name matched is ASCII: the set's order is JavaScript's.
    let mut found = BTreeSet::new();
    for (pattern, prefix) in [(framework, ""), (service, DI_PREFIX)] {
        for m in pattern.all_u(&text)? {
            if let Some(name) = m.group(&text, 1) {
                found.insert(format!("{prefix}{}", String::from_utf16_lossy(name)));
            }
        }
    }
    Ok(found.into_iter().collect())
}
