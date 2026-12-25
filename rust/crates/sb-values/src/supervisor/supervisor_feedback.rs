//! `detectSupervisorFeedbackLanguage` of `supervisor/supervisor-feedback.ts`.

use sb_js::JsString;

use crate::js_regex::test;

js_regex!(
    TURKISH_HINT_RE,
    r"[ğüşöçıİ]|\b(?:ve|için|şu|hata|düzelt|incele|bak|çöz|dosya|ekle|güncelle|görev|dağıt)\b",
    "iu"
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupervisorFeedbackLanguage {
    En,
    Tr,
}

impl SupervisorFeedbackLanguage {
    pub fn as_str(self) -> &'static str {
        match self {
            SupervisorFeedbackLanguage::En => "en",
            SupervisorFeedbackLanguage::Tr => "tr",
        }
    }
}

pub fn detect_supervisor_feedback_language(task: &JsString) -> SupervisorFeedbackLanguage {
    if test(&TURKISH_HINT_RE, task.units()) {
        SupervisorFeedbackLanguage::Tr
    } else {
        SupervisorFeedbackLanguage::En
    }
}
