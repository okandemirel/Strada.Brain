//! `tasks/provider-bench-notice.ts`: announce a provider the chain benched for a refused key.

use std::collections::HashSet;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{IChannelSender, send_channel_notice};
use sb_contracts::tasks::types::{SYSTEM_RUN_CHANNELS, Task};
use sb_js::JsString;
use sb_js::number::{js_max, number_to_string, round};
use sb_providers::agents::providers::provider_health::CredentialBenchEvent;
use sb_values::supervisor::supervisor_feedback::{
    SupervisorFeedbackLanguage, detect_supervisor_feedback_language,
};

use crate::error_text;
use crate::js::{Level, awaited, log};

const HOUR_MS: f64 = 60.0 * 60.0 * 1000.0;
const MINUTE_MS: f64 = 60.0 * 1000.0;

fn span(ms: f64, language: SupervisorFeedbackLanguage) -> String {
    let tr = language == SupervisorFeedbackLanguage::Tr;
    if ms >= HOUR_MS {
        let hours = number_to_string(round(ms / HOUR_MS));
        return format!("{hours} {}", if tr { "saat" } else { "h" });
    }
    let minutes = number_to_string(js_max(1.0, round(ms / MINUTE_MS)));
    format!("{minutes} {}", if tr { "dk" } else { "min" })
}

/// `sentence` is for the user; `note` is for the task record and carries the refusal.
#[derive(Clone, Debug, PartialEq)]
pub struct BenchNotice {
    pub sentence: JsString,
    pub note: JsString,
}

/// The language follows the task's own prompt.
pub fn build_provider_bench_notice(prompt: &JsString, event: &CredentialBenchEvent) -> BenchNotice {
    let language = detect_supervisor_feedback_language(prompt);
    let length = span(event.benched_for_ms, language);
    let provider = &event.provider;
    let tr = language == SupervisorFeedbackLanguage::Tr;
    let next = match &event.continuing_on {
        None => String::new(),
        Some(None) if tr => "işi sürdürecek başka sağlayıcı kalmadı".to_owned(),
        Some(None) => "no other provider is left to continue the work".to_owned(),
        Some(Some(seat)) if tr => format!("iş {seat} ile sürüyor"),
        Some(Some(seat)) => format!("the work continues on {seat}"),
    };
    let after = if next.is_empty() {
        String::new()
    } else {
        format!("; {next}")
    };
    let (sentence, mut note) = if tr {
        (
            format!("{provider} anahtarı reddedildi, bu oturum boyunca ({length}) devre dışı{after}."),
            JsString::from(
                format!("Sağlayıcı {provider} anahtar reddi nedeniyle {length} bekletildi{after}. Hata: ")
                    .as_str(),
            ),
        )
    } else {
        (
            format!("{provider}'s key was refused, so it is set aside for this session ({length}){after}."),
            JsString::from(
                format!("Provider {provider} benched for {length} after its key was refused{after}. Error: ")
                    .as_str(),
            ),
        )
    };
    note.push(&event.reason);
    BenchNotice {
        sentence: sentence.as_str().into(),
        note,
    }
}

/// What the announcement takes from the task manager.
pub trait BenchTasks {
    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError>;
    fn add_progress(&self, task_id: &str, note: &JsString) -> Result<(), AppError>;
}

/// Write the bench into every active task's record and tell each chat once. Best-effort: a
/// failed write or send never reaches the chain that failed over.
///
/// # Errors
///
/// What listing the active tasks threw.
pub async fn announce_credential_bench(
    channel: &dyn IChannelSender,
    tasks: &dyn BenchTasks,
    event: &CredentialBenchEvent,
) -> Result<(), AppError> {
    let mut told = HashSet::new();
    for task in tasks.list_all_active_tasks()? {
        let notice = build_provider_bench_notice(&task.prompt, event);
        if let Err(error) = tasks.add_progress(&task.id, &notice.note) {
            log(
                Level::Debug,
                "Provider bench note was not recorded",
                [
                    ("taskId", task.id.as_str().into()),
                    ("error", error_text(&error).into()),
                ],
            );
        }
        if SYSTEM_RUN_CHANNELS.contains(&task.channel_type.as_str()) || told.contains(&task.chat_id)
        {
            continue;
        }
        told.insert(task.chat_id.clone());
        if let Err(error) = awaited(send_channel_notice(
            channel,
            &task.chat_id,
            &notice.sentence,
        ))
        .await
        {
            log(
                Level::Warn,
                "Provider bench notice was not delivered",
                [
                    ("chatId", task.chat_id.as_str().into()),
                    ("error", error_text(&error).into()),
                ],
            );
        }
    }
    Ok(())
}
