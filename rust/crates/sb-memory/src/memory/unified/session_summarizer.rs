//! `memory/unified/session-summarizer.ts`: a structured summary of a session, made by the
//! configured provider. Every failure gives the empty summary.

use super::memory_store::js_thrown;
use std::rc::Rc;

use sb_budget::agents::providers::billed_call::{
    OwnerlessBilling, ProviderCallBilling, billed_chat,
};
use sb_budget::budget::budget_types::BudgetSource;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_js::Regex;
use sb_js::json::{self, Value};
use sb_log::log;
use sb_log::logger::{MetaValue, error_value};
use sb_rt::start;

use super::task_execution_store::TaskExecutionStore;

/// What a session came to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionSummary {
    /// The model's narrative summary.
    pub summary: JsString,
    /// The model's arrays, with whatever they hold.
    pub key_decisions: Vec<Value>,
    pub open_items: Vec<Value>,
    pub topics: Vec<Value>,
}

/// What the summarizer asks of the task execution store.
pub trait SessionSummaryStore {
    fn update_session_summary(
        &self,
        scope_key: &str,
        summary: &JsString,
        open_items: &[Value],
        topics: &[Value],
    ) -> Result<(), AppError>;
}

/// The items `redactSecrets` can take: a text. Anything else is the error it throws.
fn texts(items: &[Value]) -> Result<Vec<JsString>, AppError> {
    items
        .iter()
        .map(|item| match item {
            Value::String(text) => Ok(text.clone()),
            other => Err(AppError {
                name: "TypeError".to_owned(),
                ..AppError::new(match other {
                    Value::Null => "Cannot read properties of null (reading 'length')",
                    Value::Undefined => "Cannot read properties of undefined (reading 'length')",
                    _ => "result.match is not a function",
                })
            }),
        })
        .collect()
}

impl SessionSummaryStore for TaskExecutionStore {
    fn update_session_summary(
        &self,
        scope_key: &str,
        summary: &JsString,
        open_items: &[Value],
        topics: &[Value],
    ) -> Result<(), AppError> {
        let (open_items, topics) = (texts(open_items)?, texts(topics)?);
        TaskExecutionStore::update_session_summary(
            self,
            scope_key,
            &summary.to_string_lossy(),
            &open_items,
            &topics,
        )
        .map(drop)
        .map_err(|error| AppError {
            name: error.name().to_owned(),
            ..AppError::new(error.to_string())
        })
    }
}

/// The call books under "daemon", as memory consolidation does: no run awaits it.
fn billing() -> ProviderCallBilling {
    ProviderCallBilling::Ownerless(OwnerlessBilling {
        purpose: "session-summary".to_owned(),
        ownerless: BudgetSource::Daemon,
        campaign_id: None,
        served: None,
    })
}

const MAX_SUMMARY_CHARS: i64 = 50_000;

const SYSTEM_PROMPT: &str = "You are a conversation summarizer. Analyze the following conversation and produce a JSON object with exactly these fields:

{
  \"summary\": \"A concise narrative summary of what was discussed (1-3 sentences)\",
  \"keyDecisions\": [\"Array of important decisions made during the conversation\"],
  \"openItems\": [\"Array of unfinished tasks, unanswered questions, or next steps\"],
  \"topics\": [\"Array of main topic keywords/tags discussed\"]
}

Respond ONLY with the JSON object. No additional text or explanation.";

fn error_meta(error: &AppError) -> MetaValue {
    error_value(
        error.name.as_str(),
        error.message.as_str(),
        None,
        error.code.as_deref().map(MetaValue::from),
        None,
    )
}

fn warn(message: &str, error: &AppError) {
    log!(Warn, message, "error" => error_meta(error));
}

/// `messages.map(..).join("\n")`.
fn format_messages(messages: &[ConversationMessage]) -> JsString {
    let lines: Vec<Vec<u16>> = messages
        .iter()
        .map(|message| {
            let (role, text) = match message {
                ConversationMessage::User(user) => ("[user] ", text_content(&user.content)),
                ConversationMessage::Assistant(assistant) => {
                    ("[assistant] ", assistant.content.clone())
                }
            };
            let mut line: Vec<u16> = role.encode_utf16().collect();
            line.extend_from_slice(text.units());
            line
        })
        .collect();
    JsString::from_units(lines.join(&u16::from(b'\n')))
}

/// The text of a message's content; blocks that are no text are skipped.
fn text_content(content: &UserContent) -> JsString {
    match content {
        UserContent::Text(text) => text.clone(),
        UserContent::Blocks(blocks) => {
            let texts: Vec<Vec<u16>> = blocks
                .iter()
                .filter_map(|block| match block {
                    MessageContent::Text { text } => Some(text.units().to_vec()),
                    _ => None,
                })
                .collect();
            JsString::from_units(texts.join(&u16::from(b' ')))
        }
    }
}

/// The text inside one markdown code fence, else the text as it came.
fn strip_markdown_fencing(text: &JsString) -> Result<JsString, AppError> {
    let mut fence =
        Regex::new(r"^```(?:json)?\s*\n?([\s\S]*?)\n?```\s*$", "").map_err(js_thrown)?;
    let trimmed = sb_js::trim_units(text.units()).to_vec();
    let found = fence.engine().try_exec(&trimmed).map_err(js_thrown)?;
    Ok(match found {
        Some(found) => JsString::from_units(found.group(&trimmed, 1).unwrap_or_default().to_vec()),
        None => text.clone(),
    })
}

fn parse_response(response: &JsString) -> Result<SessionSummary, AppError> {
    let cleaned = strip_markdown_fencing(response)?;
    let cleaned = JsString::from_units(sb_js::trim_units(cleaned.units()).to_vec());
    let Ok(parsed) = json::parse_js(&cleaned) else {
        return Ok(SessionSummary::default());
    };
    let Value::Object(object) = &parsed else {
        return Ok(SessionSummary::default());
    };
    let list = |name: &str| {
        object
            .get(name)
            .and_then(Value::as_array)
            .map(<[Value]>::to_vec)
            .unwrap_or_default()
    };
    Ok(SessionSummary {
        summary: object
            .get("summary")
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_default(),
        key_decisions: list("keyDecisions"),
        open_items: list("openItems"),
        topics: list("topics"),
    })
}

/// `SessionSummarizer`.
#[derive(Clone)]
pub struct SessionSummarizer {
    llm_provider: Rc<dyn IAIProvider>,
    task_execution_store: Rc<dyn SessionSummaryStore>,
}

impl SessionSummarizer {
    pub fn new(
        llm_provider: Rc<dyn IAIProvider>,
        task_execution_store: Rc<dyn SessionSummaryStore>,
    ) -> Self {
        SessionSummarizer {
            llm_provider,
            task_execution_store,
        }
    }

    /// Never fails: no messages or a failed call give the empty summary.
    pub async fn summarize(
        &self,
        _chat_id: &str,
        messages: Vec<ConversationMessage>,
    ) -> SessionSummary {
        if messages.is_empty() {
            return SessionSummary::default();
        }
        match self.asked(&messages).await {
            Ok(summary) => summary,
            Err(error) => {
                warn("Session summarization failed", &error);
                SessionSummary::default()
            }
        }
    }

    async fn asked(&self, messages: &[ConversationMessage]) -> Result<SessionSummary, AppError> {
        let mut transcript = format_messages(messages);
        if transcript.len() as i64 > MAX_SUMMARY_CHARS {
            // Keep the most recent.
            transcript = transcript.slice(-MAX_SUMMARY_CHARS, None);
        }
        let user_message = ConversationMessage::User(UserMessage {
            content: UserContent::Text(transcript),
        });
        let response = billed_chat(
            self.llm_provider.clone(),
            billing(),
            JsString::from(SYSTEM_PROMPT),
            vec![user_message],
            Vec::new(),
            None,
        )
        .await?;
        parse_response(&response.text)
    }

    /// Summarizes and keeps the result in task execution memory. A failure to keep it is
    /// logged; the summary is returned all the same.
    pub async fn summarize_and_update_profile(
        &self,
        chat_id: String,
        messages: Vec<ConversationMessage>,
    ) -> SessionSummary {
        let this = self.clone();
        let id = chat_id.clone();
        let summary = start(async move { this.summarize(&id, messages).await }).await;

        if !summary.summary.is_empty() {
            // Open items go along with the summary, for the next session's context.
            let mut full = summary.summary.units().to_vec();
            if !summary.open_items.is_empty() {
                full.extend("\n\nOpen items: ".encode_utf16());
                match join(&summary.open_items) {
                    Ok(joined) => full.extend_from_slice(joined.units()),
                    Err(error) => {
                        warn(
                            "Failed to update task execution memory after summarization",
                            &error,
                        );
                        return summary;
                    }
                }
            }
            let kept = self.task_execution_store.update_session_summary(
                &chat_id,
                &JsString::from_units(full),
                &summary.open_items,
                &summary.topics,
            );
            if let Err(error) = kept {
                warn(
                    "Failed to update task execution memory after summarization",
                    &error,
                );
            }
        }
        summary
    }
}

/// How deep `join` goes into nested arrays before Node's stack runs out.
const JOIN_DEPTH: usize = 3_000;

/// `items.join("; ")`.
fn join(items: &[Value]) -> Result<JsString, AppError> {
    let mut out: Vec<u16> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.extend("; ".encode_utf16());
        }
        append_element(&mut out, item, &mut sb_js::DepthGuard::new(JOIN_DEPTH))?;
    }
    Ok(JsString::from_units(out))
}

/// One element as `join` writes it: `null` and `undefined` are empty, an array is its own
/// elements joined with ",", and an object is `[object Object]`.
fn append_element(
    out: &mut Vec<u16>,
    item: &Value,
    depth: &mut sb_js::DepthGuard,
) -> Result<(), AppError> {
    match item {
        Value::Null | Value::Undefined => {}
        Value::Bool(b) => out.extend(if *b { "true" } else { "false" }.encode_utf16()),
        Value::Number(n) => out.extend(sb_js::number::number_to_string(*n).encode_utf16()),
        Value::String(s) => out.extend_from_slice(s.units()),
        Value::Array(items) => depth
            .enter(|depth| {
                for (i, inner) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(u16::from(b','));
                    }
                    append_element(out, inner, depth)?;
                }
                Ok::<(), AppError>(())
            })
            .map_err(js_thrown)??,
        Value::Object(_) => out.extend("[object Object]".encode_utf16()),
    }
    Ok(())
}
