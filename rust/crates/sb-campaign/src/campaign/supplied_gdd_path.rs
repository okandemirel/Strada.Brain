//! `campaign/supplied-gdd-path.ts`: where a supplied design that nobody has confirmed yet is kept.
//! Nothing is overwritten for it.

use sb_js::JsString;

/// The first of docs/<name>.md, docs/<name>-2.md, … that is free or already holds this text.
#[must_use]
pub fn unused_docs_path(project_root: &str, base_name: &str, text: &JsString) -> String {
    let mut copy = 1_u64;
    loop {
        let rel_path = if copy == 1 {
            format!("docs/{base_name}.md")
        } else {
            format!("docs/{base_name}-{copy}.md")
        };
        let abs_path = sb_js::path::join(&[project_root, &rel_path]);
        if !std::path::Path::new(&abs_path).exists() {
            return rel_path;
        }
        // Something unreadable stands there; it is not ours to replace.
        if let Ok(bytes) = std::fs::read(&abs_path)
            && String::from_utf8_lossy(&bytes)
                .encode_utf16()
                .eq(text.units().iter().copied())
        {
            return rel_path;
        }
        copy += 1;
    }
}
