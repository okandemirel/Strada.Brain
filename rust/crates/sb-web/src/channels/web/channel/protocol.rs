//! The placeholder texts the portal sends in place of a message.

use sb_js::{JsString, to_lower_case, trim};
use sb_values::common::attachment_placeholders::FILE_ATTACHMENT_PLACEHOLDERS;

/// Voice message placeholders (all supported languages).
const VOICE_PLACEHOLDERS: [&str; 8] = [
    "(voice message)",
    "(sesli mesaj)",
    "(mensaje de voz)",
    "(sprachnachricht)",
    "(음성 메시지)",
    "(message vocal)",
    "（语音消息）",
    "(音声メッセージ)",
];

/// `WEB_PLACEHOLDER_TEXTS.has(text.trim().toLowerCase())`.
pub(super) fn is_frontend_placeholder_text(text: &JsString) -> bool {
    // A lone surrogate is in no placeholder.
    let Some(text) = text.to_utf8() else {
        return false;
    };
    let lowered = to_lower_case(trim(&text));
    VOICE_PLACEHOLDERS
        .iter()
        .chain(FILE_ATTACHMENT_PLACEHOLDERS.iter())
        .any(|placeholder| *placeholder == lowered)
}
