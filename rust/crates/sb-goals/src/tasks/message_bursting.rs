//! `tasks/message-bursting.ts`: several messages sent before an answer, taken as one.

use sb_js::JsString;

use crate::text::{self, js};

/// Its own `TURKISH_HINT_RE`: it also knows `mesaj`.
const TURKISH_HINT_RE: &str =
    r"[ğüşöçıİ]|\b(?:ve|için|şu|hata|düzelt|incele|bak|çöz|dosya|ekle|güncelle|mesaj)\b";

/// `buildBatchedPrompt(messages)`, given the `text` of each message.
pub fn build_batched_prompt(messages: &[JsString]) -> JsString {
    if let [only] = messages {
        return only.clone();
    }

    let mut parts = vec![
        js!(
            "The user sent ",
            messages.len(),
            " consecutive messages before you responded. Treat them as one ordered request."
        ),
        JsString::new(),
    ];
    parts.extend(
        messages.iter().enumerate().map(|(index, message)| {
            js!("[User message ", index + 1, "]\n", text::trimmed(message))
        }),
    );
    text::join(&parts, "\n\n")
}

pub fn build_burst_or_queue_notice(
    messages: &[JsString],
    queued_behind_active_task: bool,
) -> Option<JsString> {
    let last = messages.last()?;
    let tr = text::test(TURKISH_HINT_RE, "iu", last.units());
    let count = messages.len();

    if queued_behind_active_task {
        if count == 1 {
            return Some(JsString::from(if tr {
                "Son mesajını kuyruğa aldım. Mevcut işi bitirir bitirmez buna geçeceğim."
            } else {
                "I queued your latest message and will pick it up as soon as the current task finishes."
            }));
        }
        return Some(if tr {
            js!(
                "Son ",
                count,
                " mesajını birlikte kuyruğa aldım. Mevcut işi bitirir bitirmez bunları sırayla işleyeceğim."
            )
        } else {
            js!(
                "I queued your last ",
                count,
                " messages together and will process them as soon as the current task finishes."
            )
        });
    }

    if count <= 1 {
        return None;
    }

    Some(if tr {
        js!(
            "Arka arkaya gelen ",
            count,
            " mesajını tek bir istek olarak birleştiriyorum."
        )
    } else {
        js!(
            "I’m combining your ",
            count,
            " consecutive messages into one ordered request."
        )
    })
}
