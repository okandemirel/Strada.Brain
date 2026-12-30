//! `engine/render.ts`: the boundary answer, the token-budget notice and the resilience events an
//! interactive channel shows.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::{AgentEvent, EmittableEvent};
use sb_contracts::learning::feedback::response_attribution::RunResponse;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_js::number::round;
use sb_log::{Meta, get_logger};
use sb_memory::memory::unified::user_profile_store::{UserProfile, UserProfileStore};
use sb_rt::start;
use sb_session::agents::orchestrator_session_manager::{FinalResponse, SessionManager, SessionRef};
use sb_values::agents::resilience_messages::{MessageKey, get_resilience_message};

use crate::agent_core::engine::budget::{BudgetDeps, get_live_interactive_token_budget};
use crate::agent_core::engine::engine_deps::EngineRunContext;
use crate::error::{js_error, session_error};

const DIAGNOSTIC_BLOCKED_RE: &str = "^Blocked checkpoint:";

/// The notice an interactive `run.ending` reason owes the user, keyed on the cause.
fn interactive_run_ending_notice(reason: &str) -> Result<Option<MessageKey>, AppError> {
    // A parent-cancelled stop is judged by the cause that cancelled the parent.
    let units: Vec<u16> = reason.encode_utf16().collect();
    let mut wrapped = RegExp::from_str(r"^parent-cancelled\((.*)\)$", "").map_err(js_error)?;
    if let Some(found) = wrapped.try_exec(&units).map_err(js_error)? {
        let inner = found.group(&units, 1).unwrap_or_default();
        return interactive_run_ending_notice(&String::from_utf16_lossy(inner));
    }
    Ok(match reason {
        "max-iterations" => Some(MessageKey::MaxStepsReached),
        // The token stop's notice is rendered by the port; the cost stop has no other.
        "budget-exhausted:cost" => Some(MessageKey::CostBudgetExceeded),
        "verdict-stop:loop-detected" => Some(MessageKey::TaskStuck),
        _ if reason.starts_with("provider-stall:")
            || reason.starts_with("hard-timeout:")
            || reason == "task-inactivity"
            || reason == "verdict-stop:health"
            || reason == "provider-failure" =>
        {
            Some(MessageKey::ProviderAbort)
        }
        _ => None,
    })
}

/// The stored language of a user (`userProfileStore.getProfile`).
pub trait ProfileStore {
    fn get_profile(&self, identity_key: &str) -> Result<Option<UserProfile>, AppError>;
}

impl ProfileStore for UserProfileStore {
    fn get_profile(&self, identity_key: &str) -> Result<Option<UserProfile>, AppError> {
        UserProfileStore::get_profile(self, identity_key).map_err(|e| AppError::new(e.to_string()))
    }
}

/// `RenderDeps`.
pub trait RenderDeps {
    fn budget_deps(&self) -> BudgetDeps;
    fn session_manager(&self) -> Rc<SessionManager>;
    fn user_profile_store(&self) -> Option<Rc<dyn ProfileStore>>;
    fn default_language(&self) -> String;
    /// The current run's final response: its warning footer and attribution. Without one the
    /// answer is sent bare.
    fn run_response(&self, _chat_id: &str) -> Result<Option<RunResponse>, AppError> {
        Ok(None)
    }
}

fn resilience(
    key: MessageKey,
    language: &str,
    params: Option<&Object>,
) -> Result<JsString, AppError> {
    get_resilience_message(key, language, params).map_err(js_error)
}

pub fn sanitize_blocked_visible_text(
    deps: &dyn RenderDeps,
    raw: &JsString,
) -> Result<(JsString, bool), AppError> {
    if raw.is_empty() {
        return Ok((JsString::new(), false));
    }
    let mut blocked = RegExp::from_str(DIAGNOSTIC_BLOCKED_RE, "i").map_err(js_error)?;
    if !blocked.try_test(raw.units()).map_err(js_error)? {
        return Ok((raw.clone(), false));
    }
    let mut meta = Meta::new();
    meta.insert("diagnostic", Value::String(raw.slice(0, Some(500))));
    get_logger()
        .map_err(|e| AppError::new(e.to_string()))?
        .warn("Loop detection blocked task", Some(meta))
        .map_err(|e| AppError::new(e.message))?;
    let stuck = resilience(MessageKey::TaskStuck, &deps.default_language(), None)?;
    let mut action =
        RegExp::from_str(r"Suggested action:\s*(.+?)(?:\nFiles t|$)", "is").map_err(js_error)?;
    let found = action.try_exec(raw.units()).map_err(js_error)?;
    let trimmed = found
        .as_ref()
        .and_then(|m| m.group(raw.units(), 1))
        .map(sb_js::trim_units)
        .filter(|t| !t.is_empty());
    let text = match trimmed {
        Some(trimmed) => {
            let mut out = stuck;
            out.push_str("\n\n**");
            out.push(&JsString::from_units(trimmed.to_vec()));
            out.push_str("**");
            out
        }
        None => stuck,
    };
    Ok((text, true))
}

/// Sanitizes a handler's visible text and, when something is left, renders it to the channel.
pub async fn emit_visible_boundary(
    deps: Rc<dyn RenderDeps>,
    chat_id: String,
    session: SessionRef,
    visible_text: Option<JsString>,
) -> Result<(JsString, bool), AppError> {
    let safe = sanitize_blocked_visible_text(deps.as_ref(), &visible_text.unwrap_or_default())?;
    if !safe.0.is_empty() {
        // The interactive terminal answer is the run's final response.
        let response = deps.run_response(&chat_id)?.map(|r| FinalResponse {
            footer: r.footer,
            response_attribution: r.attribution,
        });
        let manager = deps.session_manager();
        let text = safe.0.clone();
        start(async move {
            manager
                .send_visible_assistant_markdown(&chat_id, &session, &text, response)
                .await
        })
        .await
        .map_err(session_error)?;
    }
    Ok(safe)
}

/// The `token_budget_exceeded` notice of the interactive token-budget stop: thousands of output
/// tokens used and allowed, in the user's language.
pub async fn port_render_interactive_budget_exceeded(
    deps: Rc<dyn RenderDeps>,
    run_ctx: Rc<EngineRunContext>,
) -> Result<(), AppError> {
    let token_budget = get_live_interactive_token_budget(&deps.budget_deps())?;
    let language = match deps.user_profile_store() {
        Some(store) => store
            .get_profile(&run_ctx.identity_key)?
            .map(|profile| profile.language),
        None => None,
    }
    .unwrap_or_else(|| deps.default_language());
    let mut params = Object::new();
    params.insert(
        "used",
        Value::Number(round(run_ctx.cumulative_output_tokens.get() / 1000.0)),
    );
    params.insert("budget", Value::Number(round(token_budget / 1000.0)));
    let message = resilience(MessageKey::TokenBudgetExceeded, &language, Some(&params))?;
    let manager = deps.session_manager();
    let chat_id = run_ctx.chat_id.clone();
    let session = run_ctx.session.clone();
    start(async move {
        manager
            .send_visible_assistant_markdown(&chat_id, &session, &message, None)
            .await
    })
    .await
    .map_err(session_error)
}

/// The spine's user-facing resilience events, rendered to an interactive channel; `enqueue` is
/// given each text and whether it is transient. The terminal answer is never rendered here.
pub fn render_interactive_resilience_event(
    event: &AgentEvent,
    language: &str,
    enqueue: &mut dyn FnMut(JsString, bool),
) -> Result<(), AppError> {
    match &event.body {
        EmittableEvent::Backoff { .. } => {
            enqueue(resilience(MessageKey::ProviderSlow, language, None)?, true);
        }
        EmittableEvent::AskUser { visible_text, .. } => {
            let text = if sb_js::trim_units(visible_text.units()).is_empty() {
                resilience(MessageKey::ProviderAskUser, language, None)?
            } else {
                visible_text.clone()
            };
            enqueue(text, false);
        }
        EmittableEvent::ShowPlan { visible_text } => enqueue(visible_text.clone(), false),
        EmittableEvent::RunEnding { reason } => {
            if let Some(notice) = interactive_run_ending_notice(reason)? {
                enqueue(resilience(notice, language, None)?, false);
            }
        }
        _ => {}
    }
    Ok(())
}
