//! `supervisor/supervisor-feedback.ts`: what the chat and the canvas are told about a
//! supervised run.

use std::collections::HashMap;

use sb_contracts::dashboard::workspace_events::{
    AgentDrawAction, AgentDrawShape, CanvasAgentDraw, CanvasLayout,
};
use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString, sort_by};
use sb_log::secret_patterns::sanitize_secrets;
pub use sb_values::supervisor::supervisor_feedback::{
    SupervisorFeedbackLanguage, detect_supervisor_feedback_language,
};

use crate::supervisor::supervisor_types::{Preference, SupervisorResult, TaggedGoalNode};
use crate::text::{self, js};

const MAX_CANVAS_TITLE: usize = 84;
const MAX_WAVE_TASKS: usize = 3;
const MAX_FALLBACK_ERROR: usize = 200;

/// `SupervisorCanvasTaskStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasTaskStatus {
    Pending,
    Running,
    Verifying,
    Done,
    Failed,
    Skipped,
}

impl CanvasTaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Verifying => "verifying",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
        }
    }
}

/// `{ language, narrative }`.
#[derive(Clone, Debug, PartialEq)]
pub struct Narrative {
    pub language: SupervisorFeedbackLanguage,
    pub narrative: JsString,
}

/// `{ language, narrative, markdown }`.
#[derive(Clone, Debug, PartialEq)]
pub struct ActivationNarrative {
    pub language: SupervisorFeedbackLanguage,
    pub narrative: JsString,
    pub markdown: JsString,
}

/// `{ language, narrative, markdown, canvasSummary }`.
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasNarrative {
    pub language: SupervisorFeedbackLanguage,
    pub narrative: JsString,
    pub markdown: JsString,
    pub canvas_summary: JsString,
}

/// `{ language, narrative, canvasSummary }`.
#[derive(Clone, Debug, PartialEq)]
pub struct SummaryNarrative {
    pub language: SupervisorFeedbackLanguage,
    pub narrative: JsString,
    pub canvas_summary: JsString,
}

/// `{ language, sentence, note }`.
#[derive(Clone, Debug, PartialEq)]
pub struct FallbackNotice {
    pub language: SupervisorFeedbackLanguage,
    pub sentence: JsString,
    pub note: JsString,
}

fn is_turkish(task: &JsString) -> (SupervisorFeedbackLanguage, bool) {
    let language = detect_supervisor_feedback_language(task);
    (language, language == SupervisorFeedbackLanguage::Tr)
}

fn lines(parts: &[JsString]) -> JsString {
    text::join(parts, "\n")
}

fn fixed(parts: &[&str]) -> JsString {
    parts.join("\n").into()
}

pub fn normalize_supervisor_progress_markdown(markdown: &JsString) -> JsString {
    let out = text::replace(markdown.units(), r"\*\*", "g", "");
    let out = text::replace(&out, r"^[ \t]*-\s+", "gm", "");
    text::trimmed(&JsString::from_units(out))
}

fn summarize_providers(nodes: &[TaggedGoalNode], tr: bool) -> JsString {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for node in nodes {
        let provider = node.assigned_provider.as_deref().unwrap_or("unknown");
        let index = *at.entry(provider).or_insert_with(|| {
            counts.push((provider, 0));
            counts.len() - 1
        });
        if let Some(entry) = counts.get_mut(index) {
            entry.1 += 1;
        }
    }
    sort_by(&mut counts, |a, b| b.1 as f64 - a.1 as f64);
    if counts.is_empty() {
        return if tr { "atanmamis" } else { "unassigned" }.into();
    }
    counts
        .iter()
        .map(|(provider, count)| format!("{provider}({count})"))
        .collect::<Vec<_>>()
        .join(", ")
        .into()
}

fn summarize_wave_tasks(nodes: &[TaggedGoalNode], tr: bool) -> JsString {
    let labels: Vec<JsString> = nodes
        .iter()
        .take(MAX_WAVE_TASKS)
        .map(|node| js!("\"", text::ellipsize(&text::trimmed(&node.task), 40), "\""))
        .collect();

    if labels.is_empty() {
        return if tr { "hazir isler" } else { "ready tasks" }.into();
    }
    let joined = text::join(&labels, ", ");
    if nodes.len() <= MAX_WAVE_TASKS {
        return joined;
    }
    let more = nodes.len() - MAX_WAVE_TASKS;
    if tr {
        js!(joined, " ve ", more, " is daha")
    } else {
        js!(joined, " and ", more, " more")
    }
}

fn canvas_priority(node: &TaggedGoalNode) -> &'static str {
    match node.capability_profile.preference {
        Preference::Quality => "high",
        Preference::Speed => "medium",
        Preference::Cost => "low",
    }
}

fn canvas_task_title(node: &TaggedGoalNode) -> JsString {
    let provider = node.assigned_provider.as_deref().unwrap_or("agent");
    text::ellipsize(
        &js!(provider, " · ", text::trimmed(&node.task)),
        MAX_CANVAS_TITLE,
    )
}

pub fn supervisor_summary_shape_id(root_id: &str) -> String {
    format!("supervisor-summary-{root_id}")
}

pub fn supervisor_node_shape_id(node_id: &str) -> String {
    format!("supervisor-node-{node_id}")
}

pub fn build_supervisor_activation_narrative(task: &JsString) -> ActivationNarrative {
    let (language, tr) = is_turkish(task);
    let (narrative, markdown) = if tr {
        (
            "Aşama: analiz ve dağıtım. Son aksiyon: isteği çok ajanlı yürütme için ayırmaya başladım. Sıradaki adım: görevleri uygun provider ve worker akışlarına dağıtacağım.",
            fixed(&[
                "**Aşama:** analiz ve dağıtım",
                "- İsteği çok ajanlı yürütme için parçalıyorum.",
                "- Sıradaki adım: görevleri uygun provider ve worker akışlarına dağıtacağım.",
            ]),
        )
    } else {
        (
            "Stage: analysis and routing. Last action: I started splitting the request for multi-agent execution. Next: I'll distribute the work across the best-fit providers and workers.",
            fixed(&[
                "**Stage:** analysis and routing",
                "- I started breaking the request into multi-agent work.",
                "- Next: I'll distribute the work across the best-fit providers and workers.",
            ]),
        )
    };
    ActivationNarrative {
        language,
        narrative: narrative.into(),
        markdown,
    }
}

/// What the user and the task record are told when the supervisor throws and one worker takes
/// the request over; `message` is the error's message, or the thrown value as text.
pub fn build_supervisor_fallback_notice(
    task: &JsString,
    message: &JsString,
) -> Result<FallbackNotice, JsError> {
    let (language, tr) = is_turkish(task);
    let clean = sanitize_secrets(message.clone())?;
    let first: Vec<u16> = clean
        .units()
        .split(|&u| u == u16::from(b'\n'))
        .next()
        .unwrap_or_default()
        .to_vec();
    let mut first = text::trimmed(&JsString::from_units(first));
    if first.is_empty() {
        first = "(no message)".into();
    }
    let detail = text::ellipsize(&first, MAX_FALLBACK_ERROR);
    let (sentence, note) = if tr {
        (
            "Birden fazla ajanla planlama hata verdi; bu isteği tek bir ajan yürütüyor.",
            js!(
                "Supervisor hata verdi; isteği tek bir ajan devralıyor. Hata: ",
                detail
            ),
        )
    } else {
        (
            "Planning across several agents failed, so one agent is handling this request on its own.",
            js!(
                "Supervisor failed; one agent takes the request over. Error: ",
                detail
            ),
        )
    };
    Ok(FallbackNotice {
        language,
        sentence: sentence.into(),
        note,
    })
}

#[derive(Clone, Copy, Debug)]
pub struct PlanParams<'a> {
    pub task: &'a JsString,
    pub node_count: f64,
    pub nodes: &'a [TaggedGoalNode],
    pub total_waves: f64,
    /// Decomposition failed twice and the whole task runs as one node.
    pub fallback: bool,
}

pub fn build_supervisor_plan_narrative(params: PlanParams<'_>) -> CanvasNarrative {
    let PlanParams {
        task,
        node_count: count,
        nodes,
        total_waves: waves,
        fallback,
    } = params;
    let (language, tr) = is_turkish(task);
    let providers = summarize_providers(nodes, tr);

    if tr {
        let mut markdown = vec![JsString::from("**Aşama:** planlama")];
        if fallback {
            markdown.push("- ⚠️ Ayrıştırma iki denemede de başarısız oldu: görevin TAMAMI tek düğüm olarak koşacak (bütçesi koşunun tamamı, ara kontrol noktası yok).".into());
        }
        markdown.extend([
            js!("- ", count, " görev üretildi."),
            js!("- Provider dağıtımı: ", providers, "."),
            js!("- Dalga planı: ", waves, "."),
            "- Sıradaki adım: ilk uygun işleri çalıştırıyorum.".into(),
        ]);
        return CanvasNarrative {
            language,
            narrative: js!(
                "Aşama: planlama. Son aksiyon: ",
                count,
                " görevi ",
                providers,
                " arasında dağıttım. Sıradaki adım: ",
                waves,
                " dalgalı yürütmeyi başlatıp ilk uygun işleri çalıştıracağım."
            ),
            markdown: lines(&markdown),
            canvas_summary: lines(&[
                "Supervisor planı hazır".into(),
                JsString::new(),
                js!("Görevler: ", count),
                js!("Provider dağıtımı: ", providers),
                js!("Dalga sayısı: ", waves),
            ]),
        };
    }

    let mut markdown = vec![JsString::from("**Stage:** planning")];
    if fallback {
        markdown.push("- ⚠️ Decomposition failed on both attempts: the WHOLE task runs as one node (its budget is the whole run, with no intermediate checkpoints).".into());
    }
    markdown.extend([
        js!("- ", count, " tasks were generated."),
        js!("- Provider distribution: ", providers, "."),
        js!("- Wave plan: ", waves, "."),
        "- Next: I'm launching the first ready tasks.".into(),
    ]);
    CanvasNarrative {
        language,
        narrative: js!(
            "Stage: planning. Last action: I distributed ",
            count,
            " tasks across ",
            providers,
            ". Next: I'll start the ",
            waves,
            "-wave execution path and launch the first ready tasks."
        ),
        markdown: lines(&markdown),
        canvas_summary: lines(&[
            "Supervisor plan ready".into(),
            JsString::new(),
            js!("Tasks: ", count),
            js!("Provider distribution: ", providers),
            js!("Wave count: ", waves),
        ]),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct WaveParams<'a> {
    pub task: &'a JsString,
    pub wave_index: f64,
    pub total_waves: f64,
    pub nodes: &'a [TaggedGoalNode],
}

/// `Math.max(a, b)`.
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

pub fn build_supervisor_wave_narrative(params: WaveParams<'_>) -> CanvasNarrative {
    let (language, tr) = is_turkish(params.task);
    let tasks = summarize_wave_tasks(params.nodes, tr);
    let wave = js!(
        params.wave_index + 1.0,
        "/",
        js_max(params.total_waves, 1.0)
    );

    if tr {
        return CanvasNarrative {
            language,
            narrative: js!(
                "Aşama: yürütme. Son aksiyon: ",
                wave,
                " dalgasında ",
                tasks,
                " için işi başlattım. Sıradaki adım: tamamlanan işleri doğrulayıp sıradaki hazır dalgayı açacağım."
            ),
            markdown: lines(&[
                "**Aşama:** yürütme".into(),
                js!("- Dalga ", wave, " başladı."),
                js!("- Bu dalga: ", tasks, "."),
                "- Sıradaki adım: tamamlanan işleri doğrulayıp sıradaki hazır dalgayı açacağım."
                    .into(),
            ]),
            canvas_summary: lines(&[
                js!("Dalga ", wave, " çalışıyor"),
                JsString::new(),
                js!("Aktif işler: ", tasks),
            ]),
        };
    }

    CanvasNarrative {
        language,
        narrative: js!(
            "Stage: execution. Last action: I launched wave ",
            wave,
            " for ",
            tasks,
            ". Next: I'll verify the completed work and unlock the next ready wave."
        ),
        markdown: lines(&[
            "**Stage:** execution".into(),
            js!("- Wave ", wave, " started."),
            js!("- This wave: ", tasks, "."),
            "- Next: I'll verify the completed work and unlock the next ready wave.".into(),
        ]),
        canvas_summary: lines(&[
            js!("Wave ", wave, " running"),
            JsString::new(),
            js!("Active tasks: ", tasks),
        ]),
    }
}

pub fn build_supervisor_verification_narrative(task: &JsString) -> CanvasNarrative {
    let (language, tr) = is_turkish(task);
    if tr {
        return CanvasNarrative {
            language,
            narrative: "Aşama: doğrulama ve sentez. Son aksiyon: paralel çıktıları birleştirip çapraz kontrol etmeye geçtim. Sıradaki adım: son cevabı tutarlı bir özet halinde kapatacağım.".into(),
            markdown: fixed(&[
                "**Aşama:** doğrulama ve sentez",
                "- Paralel çıktıları birleştirip çapraz kontrole geçtim.",
                "- Sıradaki adım: son cevabı tutarlı bir özet halinde kapatacağım.",
            ]),
            canvas_summary: fixed(&[
                "Doğrulama sürüyor",
                "",
                "Paralel çıktılar çapraz kontrol ediliyor.",
            ]),
        };
    }
    CanvasNarrative {
        language,
        narrative: "Stage: verification and synthesis. Last action: I moved into cross-checking the parallel outputs. Next: I'll close with a coherent final answer.".into(),
        markdown: fixed(&[
            "**Stage:** verification and synthesis",
            "- I moved into cross-checking the parallel outputs.",
            "- Next: I'll close with a coherent final answer.",
        ]),
        canvas_summary: fixed(&[
            "Verification in progress",
            "",
            "Parallel outputs are being cross-checked.",
        ]),
    }
}

/// What the verify stage measured, for the closing sentence.
#[derive(Clone, Debug, PartialEq)]
pub struct Verification {
    pub verified: f64,
    pub candidates: f64,
    pub scope_label: Option<JsString>,
}

pub fn build_supervisor_completion_narrative(
    task: &JsString,
    result: &SupervisorResult,
    verification: Option<&Verification>,
) -> SummaryNarrative {
    let (language, tr) = is_turkish(task);
    let verified = verification.map_or(0.0, |v| v.verified);
    let candidates = verification.map_or(0.0, |v| v.candidates);
    let scope = verification
        .and_then(|v| v.scope_label.clone())
        .unwrap_or_else(|| "nodes".into());
    let done = js!(result.succeeded, "/", result.total_nodes);
    if tr {
        let scope = if scope.to_utf8().as_deref() == Some("critical nodes") {
            "kritik düğümden"
        } else {
            "düğümden"
        };
        let clause = if verified > 0.0 {
            js!(
                "(",
                candidates,
                " ",
                scope,
                " ",
                verified,
                "'i bağımsız doğrulandı)"
            )
        } else {
            "(bağımsız doğrulanan düğüm yok)".into()
        };
        return SummaryNarrative {
            language,
            narrative: js!(
                "Aşama: kapanış. Son aksiyon: ",
                done,
                " görevi tamamlayıp çıktıları birleştirdim. Sıradaki adım: sonucu kullanıcıya teslim ediyorum ",
                clause,
                "."
            ),
            canvas_summary: lines(&[
                "Supervisor tamamlandı".into(),
                JsString::new(),
                js!("Başarılı: ", done),
                js!("Başarısız: ", result.failed),
                js!("Atlandı: ", result.skipped),
            ]),
        };
    }

    let clause = if verified > 0.0 {
        js!(
            "(",
            verified,
            " of ",
            candidates,
            " ",
            scope,
            " independently verified)"
        )
    } else {
        "(no node was independently verified)".into()
    };
    SummaryNarrative {
        language,
        narrative: js!(
            "Stage: closure. Last action: I merged the outputs after completing ",
            done,
            " tasks. Next: I'm delivering the result to the user ",
            clause,
            "."
        ),
        canvas_summary: lines(&[
            "Supervisor completed".into(),
            JsString::new(),
            js!("Succeeded: ", done),
            js!("Failed: ", result.failed),
            js!("Skipped: ", result.skipped),
        ]),
    }
}

pub fn build_supervisor_abort_narrative(task: &JsString, reason: &JsString) -> SummaryNarrative {
    let (language, tr) = is_turkish(task);
    let reason = text::ellipsize(&text::trimmed(reason), 140);
    if tr {
        return SummaryNarrative {
            language,
            narrative: js!(
                "Aşama: kesinti. Son aksiyon: supervisor akışı \"",
                reason,
                "\" nedeniyle durdu. Sıradaki adım: güvenli şekilde kısmi sonucu bırakıp normal akışa geri döneceğim."
            ),
            canvas_summary: lines(&[
                "Supervisor kesildi".into(),
                JsString::new(),
                js!("Neden: ", reason),
            ]),
        };
    }
    SummaryNarrative {
        language,
        narrative: js!(
            "Stage: interruption. Last action: the supervisor flow stopped because \"",
            reason,
            "\". Next: I'll fall back safely with the partial result or the standard path."
        ),
        canvas_summary: lines(&[
            "Supervisor interrupted".into(),
            JsString::new(),
            js!("Reason: ", reason),
        ]),
    }
}

pub fn build_supervisor_node_narrative(
    task: &JsString,
    node: &TaggedGoalNode,
    status: CanvasTaskStatus,
    reason: Option<&JsString>,
) -> Narrative {
    let (language, tr) = is_turkish(task);
    let provider =
        node.assigned_provider
            .as_deref()
            .unwrap_or(if tr { "atanmamis" } else { "unassigned" });
    let label = text::ellipsize(&text::trimmed(&node.task), 72);
    // An empty reason is no reason.
    let why = |prefix: &str| match reason.filter(|r| !r.is_empty()) {
        Some(reason) => js!(prefix, text::ellipsize(reason, 100)),
        None => JsString::new(),
    };

    let narrative = match (status, tr) {
        (CanvasTaskStatus::Running, true) => js!(
            "Aşama: yürütme. Son aksiyon: \"",
            label,
            "\" işi ",
            provider,
            " üzerinde çalışmaya başladı. Sıradaki adım: bu çıktıyı tamamlayıp doğrulama kuyruğuna alacağım."
        ),
        (CanvasTaskStatus::Running, false) => js!(
            "Stage: execution. Last action: \"",
            label,
            "\" started running on ",
            provider,
            ". Next: I'll finish this output and move it into verification."
        ),
        (CanvasTaskStatus::Verifying, true) => js!(
            "Aşama: doğrulama. Son aksiyon: \"",
            label,
            "\" çıktısını gözden geçirmeye aldım. Sıradaki adım: onaylayıp senteze bağlayacağım."
        ),
        (CanvasTaskStatus::Verifying, false) => js!(
            "Stage: verification. Last action: I moved \"",
            label,
            "\" into review. Next: I'll approve it and fold it into synthesis."
        ),
        (CanvasTaskStatus::Done, true) => js!(
            "Aşama: tamamlama. Son aksiyon: \"",
            label,
            "\" işi ",
            provider,
            " üzerinde bitti. Sıradaki adım: bağımlı işleri ve sentezi güncelleyeceğim."
        ),
        (CanvasTaskStatus::Done, false) => js!(
            "Stage: completion. Last action: \"",
            label,
            "\" finished on ",
            provider,
            ". Next: I'll update the dependent work and synthesis state."
        ),
        (CanvasTaskStatus::Failed, true) => js!(
            "Aşama: hata yönetimi. Son aksiyon: \"",
            label,
            "\" işi ",
            provider,
            " üzerinde başarısız oldu. Sıradaki adım: hatayı değerlendirip kalan planı buna göre güncelleyeceğim.",
            why(" Neden: ")
        ),
        (CanvasTaskStatus::Failed, false) => js!(
            "Stage: failure handling. Last action: \"",
            label,
            "\" failed on ",
            provider,
            ". Next: I'll assess the failure and adjust the remaining plan accordingly.",
            why(" Reason: ")
        ),
        (CanvasTaskStatus::Skipped, true) => js!(
            "Aşama: akış uyarlama. Son aksiyon: \"",
            label,
            "\" işi atlandı. Sıradaki adım: bağımlılıkları yeniden hizalayıp yürütmeye devam edeceğim."
        ),
        (CanvasTaskStatus::Skipped, false) => js!(
            "Stage: flow adjustment. Last action: \"",
            label,
            "\" was skipped. Next: I'll realign the remaining dependencies and continue execution."
        ),
        (CanvasTaskStatus::Pending, true) => js!(
            "Aşama: planlama. Son aksiyon: \"",
            label,
            "\" işi kuyruğa alındı. Sıradaki adım: hazır olduğunda yürütmeye başlayacağım."
        ),
        (CanvasTaskStatus::Pending, false) => js!(
            "Stage: planning. Last action: \"",
            label,
            "\" is queued. Next: I'll start it as soon as it becomes ready."
        ),
    };
    Narrative {
        language,
        narrative,
    }
}

fn shape(kind: &str, id: String, props: Vec<(&str, Value)>) -> AgentDrawShape {
    AgentDrawShape {
        r#type: Some(kind.to_owned()),
        id,
        props: props.into_iter().collect::<Object>(),
        position: None,
        connections: None,
    }
}

fn draw(action: AgentDrawAction, intent: &str, shapes: Vec<AgentDrawShape>) -> CanvasAgentDraw {
    CanvasAgentDraw {
        action,
        shapes,
        layout: None,
        viewport: None,
        intent: Some(intent.into()),
        auto_switch: Some(false),
        conversation_id: None,
    }
}

fn node_props(node: &TaggedGoalNode, status: CanvasTaskStatus) -> Vec<(&'static str, Value)> {
    let mut props = Vec::new();
    if status == CanvasTaskStatus::Pending {
        props.push(("w", Value::Number(260.0)));
        props.push(("h", Value::Number(132.0)));
    }
    props.push(("title", Value::String(canvas_task_title(node))));
    props.push(("status", status.as_str().into()));
    props.push(("priority", canvas_priority(node).into()));
    props
}

pub fn build_supervisor_canvas_plan(
    root_id: &str,
    nodes: &[TaggedGoalNode],
    summary: &JsString,
) -> CanvasAgentDraw {
    let mut shapes = vec![shape(
        "note-block",
        supervisor_summary_shape_id(root_id),
        vec![
            ("w", Value::Number(320.0)),
            ("h", Value::Number(180.0)),
            ("content", Value::String(summary.clone())),
            ("color", "#89b4fa".into()),
        ],
    )];
    shapes.extend(nodes.iter().map(|node| {
        shape(
            "task-card",
            supervisor_node_shape_id(&node.id),
            node_props(node, CanvasTaskStatus::Pending),
        )
    }));
    CanvasAgentDraw {
        layout: Some(CanvasLayout::Flow),
        ..draw(AgentDrawAction::Draw, "supervisor:plan", shapes)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SummaryTone {
    #[default]
    Info,
    Active,
    Success,
    Error,
}

pub fn build_supervisor_canvas_summary_update(
    root_id: &str,
    summary: &JsString,
    tone: SummaryTone,
) -> CanvasAgentDraw {
    let color = match tone {
        SummaryTone::Success => "#a6e3a1",
        SummaryTone::Error => "#f38ba8",
        SummaryTone::Active => "#f9e2af",
        SummaryTone::Info => "#89b4fa",
    };
    let shape = shape(
        "note-block",
        supervisor_summary_shape_id(root_id),
        vec![
            ("content", Value::String(summary.clone())),
            ("color", color.into()),
        ],
    );
    draw(AgentDrawAction::Update, "supervisor:summary", vec![shape])
}

pub fn build_supervisor_canvas_node_update(
    node: &TaggedGoalNode,
    status: CanvasTaskStatus,
) -> CanvasAgentDraw {
    let shape = shape(
        "task-card",
        supervisor_node_shape_id(&node.id),
        node_props(node, status),
    );
    draw(
        AgentDrawAction::Update,
        "supervisor:node-status",
        vec![shape],
    )
}
