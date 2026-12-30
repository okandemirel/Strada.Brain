//! `supervisor/stopped-plan-summary.ts`: what a supervised run that did not finish says about
//! its steps.
//!
//! A reason with content is kept word for word, and in parentheses: this text is read by
//! machines as well as by people.

use std::cell::RefCell;
use std::collections::HashMap;

use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus};
use sb_js::jsre::{self, RegExp};
use sb_js::{JsString, trim_units};
use sb_values::agents::autonomy::terminal_key::TerminalKey;
use sb_values::supervisor::supervisor_feedback::{
    SupervisorFeedbackLanguage, detect_supervisor_feedback_language,
};
use sb_values::text_formatting::clip_flat;

use crate::supervisor::text::{head, join, js, trimmed};

/// The plan a run carried out: the request it was made for, and its steps.
#[derive(Clone, Debug)]
pub struct StoppedPlan {
    /// Decides the language the summary is written in.
    pub request: JsString,
    /// The plan's nodes as `(id, task)`; a step is named by its task text.
    pub nodes: Vec<(String, JsString)>,
}

/// A step name longer than this is cut.
const MAX_STEP_NAME: usize = 120;

thread_local! {
    /// A reason made of nothing but a status word says nothing about why.
    static BARE_STATUS_RE: RefCell<RegExp> = RefCell::new(jsre::fixed(
        r"^(?:worker\s+)?(?:blocked|failed|skipped)\.?$|^no output$",
        "i",
    ));
}

fn ended_because(key: TerminalKey) -> (&'static str, &'static str) {
    match key {
        TerminalKey::TaskStuck => (
            "it kept trying without making progress",
            "ilerleme kaydetmeden denemeyi sürdürdü",
        ),
        TerminalKey::MaxStepsReached => (
            "it used every step it was allowed",
            "izin verilen adımların hepsini kullandı",
        ),
        TerminalKey::TokenBudgetExceeded => {
            ("it used up its token budget", "token bütçesini bitirdi")
        }
        TerminalKey::CutShort => (
            "a time or cost limit cut it short",
            "bir süre ya da maliyet sınırı onu yarıda kesti",
        ),
        TerminalKey::Error => ("it stopped on an error", "bir hatayla durdu"),
        TerminalKey::ProviderQuota => (
            "the AI provider's quota ran out",
            "yapay zekâ sağlayıcısının kotası bitti",
        ),
        TerminalKey::ProviderAbort => (
            "the AI provider stopped answering",
            "yapay zekâ sağlayıcısı yanıt vermeyi bıraktı",
        ),
        TerminalKey::ProviderAskUser => (
            "the AI provider kept failing",
            "yapay zekâ sağlayıcısı art arda hata verdi",
        ),
        TerminalKey::Interrupted => ("it was interrupted", "yarıda kesildi"),
        TerminalKey::Done => (
            "it ended without a usable result",
            "kullanılabilir bir sonuç vermeden bitti",
        ),
    }
}

fn pick(phrase: (&str, &str), language: SupervisorFeedbackLanguage) -> JsString {
    if language == SupervisorFeedbackLanguage::Tr {
        phrase.1.into()
    } else {
        phrase.0.into()
    }
}

/// Why a failed or blocked step stopped: its own words, or its terminal key when it said only
/// a status.
fn failed_because(result: &NodeResult, language: SupervisorFeedbackLanguage) -> JsString {
    let said = match &result.blocked_reason {
        Some(reason) if !trim_units(reason.units()).is_empty() => trimmed(reason),
        _ => trimmed(&result.output),
    };
    let bare = BARE_STATUS_RE.with_borrow_mut(|re| {
        re.last_index = 0;
        re.test(said.units())
    });
    if !said.is_empty() && !bare {
        return said;
    }
    pick(
        result
            .terminal_key
            .map_or(("it gave no reason", "bir neden bildirmedi"), ended_because),
        language,
    )
}

/// The dispatcher's two skip reasons, in words.
fn skipped_because(result: &NodeResult, language: SupervisorFeedbackLanguage) -> JsString {
    let said = trimmed(&result.output);
    match said.to_utf8().as_deref() {
        Some("Skipped: dependency failed") => pick(
            (
                "a step it depends on did not finish",
                "bağlı olduğu bir adım tamamlanmadı",
            ),
            language,
        ),
        Some("Skipped: budget exhausted") => pick(
            (
                "too many steps had failed, so no new step was started",
                "çok sayıda adım başarısız olduğu için yeni adım başlatılmadı",
            ),
            language,
        ),
        _ if said.is_empty() => pick(("it was skipped", "atlandı"), language),
        _ => said,
    }
}

/// Names a step by its task text; a step whose text is unknown is named by its position. The
/// one place a step gets its name: no goal id is ever printed.
pub fn step_namer(
    plan: Option<&StoppedPlan>,
    language: SupervisorFeedbackLanguage,
) -> impl Fn(&NodeResult, usize) -> JsString {
    let tr = language == SupervisorFeedbackLanguage::Tr;
    let task_of: HashMap<String, JsString> = plan
        .map(|plan| plan.nodes.iter().cloned().collect())
        .unwrap_or_default();
    move |result, index| {
        let task = task_of.get(&result.node_id).map(trimmed);
        match task {
            Some(task) if !task.is_empty() => {
                let name = js!("\"", clip_flat(&task, MAX_STEP_NAME), "\"");
                if tr { js!(name, " adımı") } else { name }
            }
            _ if tr => js!(index + 1, ". adım"),
            _ => js!("step ", index + 1),
        }
    }
}

fn language_of(plan: Option<&StoppedPlan>) -> SupervisorFeedbackLanguage {
    plan.map_or(SupervisorFeedbackLanguage::En, |plan| {
        detect_supervisor_feedback_language(&plan.request)
    })
}

/// The per-step lines of a resume re-verification that did not pass, each step named by its
/// task.
pub fn describe_unapproved_steps(results: &[NodeResult], plan: &StoppedPlan) -> JsString {
    let name_of = step_namer(Some(plan), language_of(Some(plan)));
    let lines: Vec<JsString> = results
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mut said = head(&r.output, 200);
            if said.is_empty() {
                said = r.status.as_str().into();
            }
            (r, js!("- ", name_of(r, i), ": ", said))
        })
        .filter(|(r, _)| r.status != NodeStatus::Ok || !r.output.is_empty())
        .map(|(_, line)| line)
        .take(8)
        .collect();
    join(&lines, "\n")
}

/// The summary of a run that stopped with work left: how many steps finished, what each
/// finished step reported, and why each other step did not finish. Steps keep their plan
/// order.
pub fn describe_stopped_plan(results: &[NodeResult], plan: Option<&StoppedPlan>) -> JsString {
    let language = language_of(plan);
    let tr = language == SupervisorFeedbackLanguage::Tr;
    let name_of = step_namer(plan, language);

    let ok = results
        .iter()
        .filter(|r| r.status == NodeStatus::Ok)
        .count();
    let mut sections = vec![if tr {
        js!("Tamamlanan adımlar: ", ok, "/", results.len(), ".")
    } else {
        js!("Steps finished: ", ok, " of ", results.len(), ".")
    }];
    let mut unfinished: Vec<JsString> = Vec::new();
    for (index, result) in results.iter().enumerate() {
        let name = name_of(result, index);
        let output = trimmed(&result.output);
        match result.status {
            NodeStatus::Ok => {
                let title = if tr {
                    js!(name, " tamamlandı")
                } else {
                    js!("Finished ", name)
                };
                sections.push(if output.is_empty() {
                    js!(title, ".")
                } else {
                    js!(title, ":\n", output)
                });
            }
            NodeStatus::Failed => {
                let title = if tr {
                    js!(name, " tamamlanamadı")
                } else {
                    js!("Could not finish ", name)
                };
                unfinished.push(js!(title, " (", failed_because(result, language), ")"));
            }
            NodeStatus::Skipped => {
                let title = if tr {
                    js!(name, " başlamadı")
                } else {
                    js!("Did not start ", name)
                };
                unfinished.push(js!(title, " (", skipped_because(result, language), ")"));
            }
            NodeStatus::Cancelled => unfinished.push(if tr {
                js!(name, " bitmeden durduruldu")
            } else {
                js!("Stopped ", name, " before it finished")
            }),
        }
    }
    if !unfinished.is_empty() {
        sections.push(join(&unfinished, "\n"));
    }
    join(&sections, "\n\n")
}
