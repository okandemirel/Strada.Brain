//! `learning/feedback/response-attribution.ts`: a reaction is about the message it is on. Each
//! sent response records its run, requester, applied instincts and the rules its footer named,
//! and a reaction resolves through that record.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::core::event_bus::{self, FeedbackReactionEvent};
use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType, ResponseAttribution, ResponseFeedbackPort,
    RunResponse, WarnedRule,
};
use sb_js::JsString;
use sb_log::{Meta, get_logger_safe};
use sb_security::security::prompt_injection::sanitize_prompt_injection;

use super::learned_text::cap_learned_text;
use crate::host::date_now;
use crate::learning::storage::learning_storage::{
    self as storage, LearningStorage, LearningStorageError, ResponseAttributionRow,
};
use crate::text::{collapse_spaces, trimmed};

/// A warn-tier rule as it fired during a run, before it becomes footer text.
#[derive(Clone, Debug, PartialEq)]
pub struct RunWarning {
    pub instinct_id: String,
    pub tool_name: String,
    /// The rule's stored name. Learned text: filtered when rendered.
    pub name: JsString,
    /// A curated seed rule rather than a learned one.
    pub seed: bool,
}

/// The footer never takes more than this many lines.
pub const WARNING_FOOTER_MAX_LINES: usize = 3;
const FOOTER_NAME_MAX_CHARS: f64 = 80.0;
const FOOTER_TOOL_MAX_CHARS: f64 = 40.0;

/// Learned text for one footer line: the prompt-injection filter, one line, capped.
fn footer_text(text: &JsString, max: f64) -> Result<JsString, LearningStorageError> {
    let filtered = sanitize_prompt_injection(text.clone())?;
    Ok(cap_learned_text(&trimmed(&collapse_spaces(&filtered)), max))
}

#[derive(Clone, Debug, Default)]
pub struct RunResponseParams {
    pub instinct_ids: Vec<String>,
    pub warnings: Vec<RunWarning>,
    pub run_id: Option<String>,
    pub requester_user_id: Option<String>,
}

/// Each once, in the order first seen.
fn unique(ids: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        if !out.contains(id) {
            out.push(id.clone());
        }
    }
    out
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.is_empty())
}

/// The footer naming each rule that warned, and the attribution the requester's reaction judges.
pub fn build_run_response(params: RunResponseParams) -> Result<RunResponse, LearningStorageError> {
    // `new Map(...)`: the first place of each id, the last warning of it.
    let mut warnings: Vec<RunWarning> = Vec::new();
    for warning in params.warnings {
        match warnings
            .iter_mut()
            .find(|w| w.instinct_id == warning.instinct_id)
        {
            Some(held) => *held = warning,
            None => warnings.push(warning),
        }
    }
    let total = warnings.len();
    if total > WARNING_FOOTER_MAX_LINES {
        warnings.truncate(WARNING_FOOTER_MAX_LINES - 1);
    }
    let named = warnings;
    let mut lines = Vec::new();
    for warning in &named {
        let kind = if warning.seed { "Curated" } else { "Learned" };
        let tool = footer_text(&warning.tool_name.as_str().into(), FOOTER_TOOL_MAX_CHARS)?;
        let name = footer_text(&warning.name, FOOTER_NAME_MAX_CHARS)?;
        lines.push(format!(
            "⚠️ {kind} rule warned before {}: {}",
            tool.to_string_lossy(),
            name.to_string_lossy()
        ));
    }
    if named.len() < total {
        lines.push(format!(
            "⚠️ …and {} more rule warnings",
            total - named.len()
        ));
    }
    Ok(RunResponse {
        attribution: ResponseAttribution {
            instinct_ids: unique(&params.instinct_ids),
            warned_rules: named
                .into_iter()
                .map(|w| WarnedRule {
                    instinct_id: w.instinct_id,
                    tool_name: w.tool_name,
                })
                .collect(),
            run_id: non_empty(params.run_id),
            requester_user_id: non_empty(params.requester_user_id),
        },
        footer: lines.join("\n"),
    })
}

/// `text` with the footer after a blank line, or unchanged when there is none.
pub fn append_warning_footer(text: &str, footer: &str) -> String {
    if footer.is_empty() {
        text.to_owned()
    } else {
        format!("{text}\n\n{footer}")
    }
}

/// [`append_warning_footer`] on text that may hold a lone surrogate.
pub fn append_warning_footer_js(text: &sb_js::JsString, footer: &str) -> sb_js::JsString {
    let mut out = text.clone();
    if !footer.is_empty() {
        out.push_str("\n\n");
        out.push_str(footer);
    }
    out
}

const DAY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
/// A reaction on a response older than this teaches nothing.
pub const RESPONSE_ATTRIBUTION_TTL_MS: f64 = 7.0 * DAY_MS;
/// The most sent-response records kept.
pub const RESPONSE_ATTRIBUTION_MAX_ENTRIES: f64 = 5_000.0;
/// How long a background run's response waits for the task system to send it.
const STAGED_TTL_MS: f64 = 60.0 * 60.0 * 1000.0;
const STAGED_MAX_ENTRIES: usize = 200;
const PRUNE_EVERY_WRITES: u32 = 100;

struct Staged {
    run_id: String,
    response: RunResponse,
    at: f64,
}

/// `ResponseAttributionLedger`: sent responses in learning storage, and in memory a background
/// run's response until the task system delivers it.
pub struct ResponseAttributionLedger {
    storage: LearningStorage,
    now: Box<dyn Fn() -> f64>,
    staged: RefCell<Vec<Staged>>,
    writes_since_prune: Cell<u32>,
}

impl ResponseAttributionLedger {
    /// `now`: `None` is `Date.now`.
    pub fn new(storage: LearningStorage, now: Option<Box<dyn Fn() -> f64>>) -> Self {
        ResponseAttributionLedger {
            storage,
            now: now.unwrap_or_else(|| Box::new(date_now)),
            staged: RefCell::default(),
            writes_since_prune: Cell::new(0),
        }
    }

    /// Holds a background run's response until its result is sent.
    pub fn stage_for_run(&self, run_id: &str, response: RunResponse) {
        let at = (self.now)();
        let mut staged = self.staged.borrow_mut();
        // A difference that is no number removes nothing.
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        staged.retain(|e| !(at - e.at > STAGED_TTL_MS) && e.run_id != run_id);
        staged.push(Staged {
            run_id: run_id.to_owned(),
            response,
            at,
        });
        while staged.len() > STAGED_MAX_ENTRIES {
            staged.remove(0);
        }
    }

    /// The staged response for a run, once.
    pub fn take_for_run(&self, run_id: &str) -> Option<RunResponse> {
        let entry = {
            let mut staged = self.staged.borrow_mut();
            let at = staged.iter().position(|e| e.run_id == run_id)?;
            staged.remove(at)
        };
        if (self.now)() - entry.at > STAGED_TTL_MS {
            return None;
        }
        Some(entry.response)
    }

    /// Remembers what one sent message is attributed to. A failed write fails nothing.
    pub fn record(
        &self,
        channel: &str,
        chat_id: &str,
        message_ref: &str,
        attribution: &ResponseAttribution,
    ) {
        if let Err(error) = self.try_record(channel, chat_id, message_ref, attribution) {
            let mut meta = Meta::new();
            meta.insert("channel", channel);
            meta.insert("error", error.to_string());
            let _ = get_logger_safe().debug("Response attribution not recorded", Some(meta));
        }
    }

    fn try_record(
        &self,
        channel: &str,
        chat_id: &str,
        message_ref: &str,
        attribution: &ResponseAttribution,
    ) -> Result<(), LearningStorageError> {
        self.storage
            .record_response_attribution(&ResponseAttributionRow {
                channel: channel.to_owned(),
                chat_id: chat_id.to_owned(),
                message_ref: message_ref.to_owned(),
                run_id: non_empty(attribution.run_id.clone()),
                requester_user_id: non_empty(attribution.requester_user_id.clone()),
                instinct_ids: attribution.instinct_ids.clone(),
                warned_rules: attribution
                    .warned_rules
                    .iter()
                    .map(|r| storage::WarnedRule {
                        instinct_id: r.instinct_id.clone(),
                        tool_name: r.tool_name.clone(),
                    })
                    .collect(),
                created_at: (self.now)(),
            })?;
        self.writes_since_prune
            .set(self.writes_since_prune.get() + 1);
        if self.writes_since_prune.get() >= PRUNE_EVERY_WRITES {
            self.writes_since_prune.set(0);
            self.prune()?;
        }
        Ok(())
    }

    /// What a reaction is attributed to. Without a ref, the chat's most recent record.
    pub fn resolve(
        &self,
        channel: &str,
        chat_id: &str,
        message_ref: Option<&str>,
    ) -> Option<ResponseAttribution> {
        let since = (self.now)() - RESPONSE_ATTRIBUTION_TTL_MS;
        let row = self
            .storage
            .get_response_attribution(channel, chat_id, message_ref, since)
            .ok()??;
        Some(ResponseAttribution {
            instinct_ids: row.instinct_ids,
            warned_rules: row
                .warned_rules
                .into_iter()
                .map(|r| WarnedRule {
                    instinct_id: r.instinct_id,
                    tool_name: r.tool_name,
                })
                .collect(),
            run_id: non_empty(row.run_id),
            requester_user_id: non_empty(row.requester_user_id),
        })
    }

    /// Drops records past the TTL and past the count bound; how many went.
    pub fn prune(&self) -> Result<f64, LearningStorageError> {
        let before = (self.now)() - RESPONSE_ATTRIBUTION_TTL_MS;
        self.storage
            .prune_response_attributions(before, RESPONSE_ATTRIBUTION_MAX_ENTRIES)
            .map(|count| count as _)
    }
}

/// Where reactions go.
pub type ReactionEmit = Rc<dyn Fn(FeedbackReactionEvent)>;

struct Port {
    ledger: Rc<ResponseAttributionLedger>,
    channel: String,
    emit: ReactionEmit,
}

impl ResponseFeedbackPort for Port {
    fn record_response(&self, chat_id: &str, message_ref: &str, attribution: ResponseAttribution) {
        self.ledger
            .record(&self.channel, chat_id, message_ref, &attribution);
    }

    fn react(
        &self,
        r#type: ReactionType,
        target: ReactionTarget,
        user_id: Option<&str>,
        source: ReactionSource,
    ) -> bool {
        // SQLite text is UTF-8: a lone surrogate is bound as U+FFFD.
        let message_ref = target.message_ref.as_ref().map(JsString::to_string_lossy);
        let Some(attribution) =
            self.ledger
                .resolve(&self.channel, &target.chat_id, message_ref.as_deref())
        else {
            return false;
        };
        if attribution.instinct_ids.is_empty() && attribution.warned_rules.is_empty() {
            return false;
        }
        let warned: Vec<event_bus::WarnedRule> = attribution
            .warned_rules
            .into_iter()
            .map(|r| event_bus::WarnedRule {
                instinct_id: r.instinct_id,
                tool_name: r.tool_name,
            })
            .collect();
        (self.emit)(FeedbackReactionEvent {
            r#type: match r#type {
                ReactionType::ThumbsUp => event_bus::FeedbackReactionType::ThumbsUp,
                ReactionType::ThumbsDown => event_bus::FeedbackReactionType::ThumbsDown,
            },
            instinct_ids: attribution.instinct_ids,
            user_id: user_id.map(str::to_owned),
            source: match source {
                ReactionSource::Reaction => event_bus::FeedbackSource::Reaction,
                ReactionSource::Button => event_bus::FeedbackSource::Button,
            },
            channel: self.channel.clone(),
            timestamp: date_now(),
            run_id: attribution.run_id,
            requester_user_id: attribution.requester_user_id,
            warned_rules: (!warned.is_empty()).then_some(warned),
        });
        true
    }
}

/// The port for one channel.
pub fn create_response_feedback_port(
    ledger: Rc<ResponseAttributionLedger>,
    channel: &str,
    emit: ReactionEmit,
) -> Rc<dyn ResponseFeedbackPort> {
    Rc::new(Port {
        ledger,
        channel: channel.to_owned(),
        emit,
    })
}
