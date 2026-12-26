//! `tasks/progress-signals.ts`: what a task's progress says to the chat.

use std::collections::HashSet;

use sb_contracts::tasks::types::{TaskProgressKind, TaskProgressSignal, TaskProgressUpdate};
use sb_js::JsString;

use crate::text::{self, js};

/// `TURKISH_HINT_RE`, flags `iu`.
pub const TURKISH_HINT_RE: &str =
    r"[ğüşöçıİ]|\b(?:ve|için|şu|hata|düzelt|incele|bak|çöz|dosya|ekle|güncelle)\b";

/// `TURKISH_HINT_RE.test(value)`.
pub fn has_turkish_hint(value: &JsString) -> bool {
    text::test(TURKISH_HINT_RE, "iu", value.units())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProgressLanguage {
    #[default]
    En,
    Tr,
    Ja,
    Ko,
    Zh,
    De,
    Es,
    Fr,
}

/// `{ current, total, unit }`.
#[derive(Clone, Debug, PartialEq)]
pub struct Milestone {
    pub current: f64,
    pub total: f64,
    pub unit: JsString,
}

pub fn to_task_progress_signal(update: &TaskProgressUpdate) -> TaskProgressSignal {
    match update {
        TaskProgressUpdate::Text(message) => TaskProgressSignal {
            kind: TaskProgressKind::Other,
            message: message.clone(),
            user_summary: None,
            reason: None,
            files: None,
            tool_names: None,
            delegation_type: None,
        },
        TaskProgressUpdate::Signal(signal) => signal.clone(),
    }
}

pub fn get_task_progress_message(update: &TaskProgressUpdate) -> JsString {
    to_task_progress_signal(update).message
}

/// `buildTaskProgressSummary(task, update, defaultLanguage, progress)`; `title` and `prompt`
/// are the task's.
pub fn build_task_progress_summary(
    title: &JsString,
    prompt: &JsString,
    update: Option<&TaskProgressUpdate>,
    default_language: ProgressLanguage,
    progress: Option<&Milestone>,
) -> JsString {
    let signal = update.map(to_task_progress_signal);
    if let Some(summary) = signal.as_ref().and_then(|s| s.user_summary.as_ref()) {
        let summary = text::trimmed(summary);
        if !summary.is_empty() {
            return summary;
        }
    }

    let language = if default_language == ProgressLanguage::Tr || has_turkish_hint(prompt) {
        ProgressLanguage::Tr
    } else {
        default_language
    };
    let tr = language == ProgressLanguage::Tr;
    let files = format_files(signal.as_ref().and_then(|s| s.files.as_deref()));
    let joined = files.join(if tr { " ve " } else { " and " });
    let pick = |turkish: &str, english: &str| JsString::from(if tr { turkish } else { english });
    let summary = |stage: [&str; 2], action: JsString, next: [&str; 2]| {
        labeled(
            tr,
            &pick(stage[0], stage[1]),
            &action,
            &pick(next[0], next[1]),
        )
    };

    let base = match signal.as_ref().map(|s| s.kind) {
        Some(TaskProgressKind::Editing) => summary(
            ["düzenleme", "editing"],
            match (tr, joined.is_empty()) {
                (true, false) => js!(joined, " üzerinde düzeltme uyguluyorum"),
                (true, true) => JsString::from("ilgili dosyalarda düzeltme uyguluyorum"),
                (false, false) => js!("I started applying fixes in ", joined),
                (false, true) => JsString::from("I started applying code fixes"),
            },
            [
                "değişiklikleri hemen doğrulayacağım",
                "I'll verify the changes immediately",
            ],
        ),
        Some(TaskProgressKind::Verification) => summary(
            ["doğrulama", "verification"],
            pick(
                "son değişiklikleri build ve kalite kontrollerine soktum",
                "I ran the latest changes through build and quality checks",
            ),
            [
                "çıkan sinyalleri teyit edip sonucu paylaşacağım",
                "I'll confirm the signals and package the result",
            ],
        ),
        Some(TaskProgressKind::Clarification) => summary(
            ["ek kanıt toplama", "evidence gathering"],
            pick(
                "eksik kararı netleştirmek için projeden ek sinyal topluyorum",
                "I gathered extra project evidence to close the missing decision",
            ),
            [
                "gerekirse bunu size net bir soruya çevireceğim",
                "I'll turn any remaining gap into a direct question if needed",
            ],
        ),
        Some(TaskProgressKind::Visibility) => summary(
            ["son kontrol", "final review"],
            pick(
                "paylaşmadan önce teknik kanıtları tekrar çapraz kontrol ediyorum",
                "I cross-checked the technical evidence before surfacing the result",
            ),
            [
                "sonucu gereksiz iç detay olmadan özetleyeceğim",
                "I'll summarize the outcome without dumping internal noise",
            ],
        ),
        Some(TaskProgressKind::Delegation) => summary(
            ["yardımcı inceleme", "delegated diagnosis"],
            pick(
                "kök neden için yardımcı agent incelemesi başlattım",
                "I started a helper-agent pass for root-cause analysis",
            ),
            [
                "bulguları ana akışa bağlayıp ilerleyeceğim",
                "I'll merge the findings back into the main execution path",
            ],
        ),
        Some(TaskProgressKind::LoopRecovery) => summary(
            ["toparlanma", "recovery"],
            pick(
                "aynı döngüye girdiğimi fark edip yaklaşımı değiştirdim",
                "I detected a repeated loop and switched strategies",
            ),
            [
                "alternatif yolu yeni kanıtla test edeceğim",
                "I'll test the alternative path against fresh evidence",
            ],
        ),
        Some(TaskProgressKind::Replanning) => summary(
            ["plan revizyonu", "replanning"],
            pick("mevcut planı revize ettim", "I revised the current plan"),
            [
                "güncellenen planla yürütmeye devam edeceğim",
                "I'll resume execution with the updated plan",
            ],
        ),
        Some(TaskProgressKind::Analysis | TaskProgressKind::Inspection) => summary(
            ["inceleme", "inspection"],
            match (tr, joined.is_empty()) {
                (true, false) => js!(joined, " ve ilgili akışı tarıyorum"),
                (true, true) => JsString::from("proje durumunu ve ilgili kanıtları tarıyorum"),
                (false, false) => js!("I'm scanning ", joined, " and the surrounding path"),
                (false, true) => {
                    JsString::from("I'm scanning the project state and surrounding evidence")
                }
            },
            [
                "ilk somut müdahale noktasını çıkaracağım",
                "I'll line up the first concrete intervention point",
            ],
        ),
        Some(TaskProgressKind::Goal) => summary(
            ["plan yürütme", "plan execution"],
            pick(
                "çalışma planını güncelledim",
                "I refreshed the execution plan",
            ),
            [
                "hazır olan bir sonraki adıma geçiyorum",
                "I'm moving into the next ready step",
            ],
        ),
        Some(TaskProgressKind::Other | TaskProgressKind::Status | TaskProgressKind::Heartbeat)
        | None => fallback_summary(title, tr),
    };

    match progress {
        None => base,
        Some(p) => {
            let label = if tr { "Durum: " } else { "Status: " };
            js!(base, " ", label, p.current, "/", p.total, " ", p.unit, ".")
        }
    }
}

fn fallback_summary(title: &JsString, tr: bool) -> JsString {
    let spaced = JsString::from_units(text::replace(title.units(), r"\s+", "g", " "));
    let normalized = text::head(&text::trimmed(&spaced), 80);
    let pick = |turkish: &str, english: &str| JsString::from(if tr { turkish } else { english });
    let action = match (normalized.is_empty(), tr) {
        (true, _) => pick(
            "görevin yürütme hattını açık tutuyorum",
            "I'm keeping the task execution path moving",
        ),
        (false, true) => js!("\"", normalized, "\" üzerinde ilerliyorum"),
        (false, false) => js!("I'm moving through \"", normalized, "\""),
    };
    labeled(
        tr,
        &pick("çalışma", "working"),
        &action,
        &pick(
            "doğruladığım sonucu paylaşacağım",
            "I'll share the verified result once it is ready",
        ),
    )
}

/// The first three distinct, non-empty base names.
fn format_files(files: Option<&[String]>) -> Vec<String> {
    let mut seen = HashSet::new();
    files
        .unwrap_or_default()
        .iter()
        .map(|file| sb_js::path::basename(file))
        .filter(|name| seen.insert(*name))
        .filter(|name| !name.is_empty())
        .take(3)
        .map(str::to_owned)
        .collect()
}

fn labeled(tr: bool, stage: &JsString, action: &JsString, next: &JsString) -> JsString {
    if tr {
        js!(
            "Aşama: ",
            stage,
            ". Son aksiyon: ",
            action,
            ". Sıradaki adım: ",
            next,
            "."
        )
    } else {
        js!(
            "Stage: ",
            stage,
            ". Last action: ",
            action,
            ". Next: ",
            next,
            "."
        )
    }
}
