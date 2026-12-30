//! `tasks/prior-progress.ts`.

use sb_js::{JsString, js_join};

/// "What the previous run already achieved", for a follow-up submission; "" when nothing is known.
pub fn format_prior_progress(touched: &[JsString], result_tail: &JsString) -> JsString {
    if touched.is_empty() && result_tail.is_empty() {
        return JsString::new();
    }
    let mut lines: Vec<JsString> =
        vec!["\n\nPREVIOUS ATTEMPT PROGRESS (verify before redoing any of it):".into()];
    if !touched.is_empty() {
        let mut block = JsString::from("Files the previous attempt already created/modified:\n");
        block.push(&file_list(touched));
        lines.push(block);
    }
    if !result_tail.is_empty() {
        let mut block = JsString::from("Its final report ended with:\n");
        block.push(result_tail);
        lines.push(block);
    }
    js_join(&lines, "\n")
}

/// `files.map((f) => `- ${f}`).join("\n")`.
pub(crate) fn file_list(files: &[JsString]) -> JsString {
    let lines: Vec<JsString> = files
        .iter()
        .map(|file| {
            let mut line = JsString::from("- ");
            line.push(file);
            line
        })
        .collect();
    js_join(&lines, "\n")
}
