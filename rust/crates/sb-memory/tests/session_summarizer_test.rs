//! `memory/unified/session-summarizer.test.ts` and `session-summarizer-usage.test.ts`. The
//! providers and the usage ledger are sb-budget's test harness.

#![allow(clippy::unwrap_used)]

#[path = "../../sb-budget/tests/common/ledger.rs"]
#[allow(dead_code)]
mod ledger;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ledger::{Harness, Scripted, counted, response, usage};
use sb_budget::budget::budget_types::BudgetSource;
use sb_budget::budget::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    AssistantMessage, ConversationMessage, MessageContent, ProviderResponse, UserContent,
    UserMessage,
};
use sb_contracts::types::index::ImageSource;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_memory::memory::unified::session_summarizer::{
    SessionSummarizer, SessionSummary, SessionSummaryStore,
};

const VALID_SUMMARY: &str = r#"{"summary":"User discussed combat system design","keyDecisions":["Use ECS pattern"],"openItems":["Implement DamageCalculator"],"topics":["combat","ECS"]}"#;

const ORCHARD_SUMMARY: &str = r#"{"summary":"The user planned a three-day orchard pruning schedule","keyDecisions":["Prune the apple trees first"],"openItems":["Buy a new pair of loppers"],"topics":["orchard","pruning"]}"#;

const ORCHARD: &str = "The user planned a three-day orchard pruning schedule";

fn run<T: 'static>(future: impl Future<Output = T> + 'static) -> T {
    let out = Rc::new(RefCell::new(None));
    let kept = out.clone();
    sb_rt::run(async move {
        let value = future.await;
        *kept.borrow_mut() = Some(value);
    })
    .unwrap();
    out.borrow_mut().take().unwrap()
}

/// One logger for the binary, whose ring holds the lines.
fn logs() {
    static DIR: std::sync::OnceLock<sb_replay::TempDir> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = sb_replay::TempDir::new().unwrap();
        create_logger("debug", &dir.join("summarizer.log")).unwrap();
        dir
    });
}

type Update = (String, String, Vec<Value>, Vec<Value>);

#[derive(Default)]
struct Store {
    updates: RefCell<Vec<Update>>,
    fail: Cell<bool>,
}

impl SessionSummaryStore for Store {
    fn update_session_summary(
        &self,
        scope_key: &str,
        summary: &JsString,
        open_items: &[Value],
        topics: &[Value],
    ) -> Result<(), AppError> {
        self.updates.borrow_mut().push((
            scope_key.to_owned(),
            summary.to_string_lossy(),
            open_items.to_vec(),
            topics.to_vec(),
        ));
        if self.fail.get() {
            return Err(AppError::new("Database write failed"));
        }
        Ok(())
    }
}

fn free_reply(text: &str) -> ProviderResponse {
    response(text, usage(0.0, 0.0), None)
}

fn provider(text: &str) -> Rc<Scripted> {
    Scripted::new("test", vec![Ok(free_reply(text))])
}

fn summarizer(provider: &Rc<Scripted>, store: &Rc<Store>) -> SessionSummarizer {
    SessionSummarizer::new(provider.clone(), store.clone())
}

fn user(text: &str) -> ConversationMessage {
    ConversationMessage::User(UserMessage {
        content: UserContent::Text(text.into()),
    })
}

fn assistant(text: &str) -> ConversationMessage {
    ConversationMessage::Assistant(AssistantMessage {
        content: text.into(),
        tool_calls: None,
        stop_reason: None,
    })
}

fn strings(values: &[&str]) -> Vec<Value> {
    values.iter().map(|v| Value::from(*v)).collect()
}

fn assert_empty(result: &SessionSummary) {
    assert_eq!(result.summary.to_string_lossy(), "");
    assert!(result.key_decisions.is_empty());
    assert!(result.open_items.is_empty());
    assert!(result.topics.is_empty());
}

fn summarize(
    provider: &Rc<Scripted>,
    chat_id: &'static str,
    messages: Vec<ConversationMessage>,
) -> SessionSummary {
    let summarizer = summarizer(provider, &Rc::default());
    run(async move { summarizer.summarize(chat_id, messages).await })
}

fn summarize_and_update(
    provider: &Rc<Scripted>,
    store: &Rc<Store>,
    chat_id: &str,
    messages: Vec<ConversationMessage>,
) -> SessionSummary {
    let summarizer = summarizer(provider, store);
    let chat_id = chat_id.to_owned();
    run(async move {
        summarizer
            .summarize_and_update_profile(chat_id, messages)
            .await
    })
}

// --- summarize -----------------------------------------------------------------------------------

#[test]
fn calls_llm_and_parses_json_response_into_session_summary() {
    let provider = provider(VALID_SUMMARY);
    let messages = vec![
        user("Let's design a combat system"),
        assistant("Sure, I suggest using ECS pattern"),
        user("Good idea, what about damage calc?"),
    ];
    let result = summarize(&provider, "chat-1", messages);

    assert_eq!(
        result.summary.to_string_lossy(),
        "User discussed combat system design"
    );
    assert_eq!(result.key_decisions, strings(&["Use ECS pattern"]));
    assert_eq!(result.open_items, strings(&["Implement DamageCalculator"]));
    assert_eq!(result.topics, strings(&["combat", "ECS"]));

    let chats = provider.chats.borrow();
    assert_eq!(chats.len(), 1);
    assert!(chats[0].system.to_string_lossy().contains("JSON"));
    assert_eq!(chats[0].messages.len(), 1);
    assert!(chats[0].tools.is_empty());
}

#[test]
fn returns_empty_summary_without_calling_llm_when_messages_is_empty() {
    let provider = provider(VALID_SUMMARY);
    assert_empty(&summarize(&provider, "chat-2", Vec::new()));
    assert!(provider.chats.borrow().is_empty());
}

#[test]
fn handles_llm_failure_gracefully() {
    let provider = Scripted::new("test", vec![Err(AppError::new("API rate limit exceeded"))]);
    assert_empty(&summarize(&provider, "chat-3", vec![user("Hello")]));
}

#[test]
fn handles_malformed_llm_json_response() {
    let provider = provider("This is not JSON at all {{{");
    assert_empty(&summarize(&provider, "chat-4", vec![user("Hello")]));
}

#[test]
fn strips_markdown_fencing_from_llm_response_before_parsing() {
    let provider = provider(&format!("```json\n{VALID_SUMMARY}\n```"));
    let result = summarize(&provider, "chat-5", vec![user("Hello")]);
    assert_eq!(
        result.summary.to_string_lossy(),
        "User discussed combat system design"
    );
    assert_eq!(result.topics, strings(&["combat", "ECS"]));
}

#[test]
fn defaults_missing_fields_to_empty_arrays() {
    let provider = provider(r#"{"summary":"Partial response"}"#);
    let result = summarize(&provider, "chat-6", vec![user("Hello")]);
    assert_eq!(result.summary.to_string_lossy(), "Partial response");
    assert!(result.key_decisions.is_empty());
    assert!(result.open_items.is_empty());
    assert!(result.topics.is_empty());
}

#[test]
fn handles_message_content_arrays_in_user_messages() {
    let provider = provider(VALID_SUMMARY);
    let messages = vec![
        ConversationMessage::User(UserMessage {
            content: UserContent::Blocks(vec![
                MessageContent::Text {
                    text: "Check this image".into(),
                },
                MessageContent::Image {
                    source: ImageSource::Url {
                        url: "https://example.com/img.png".to_owned(),
                    },
                },
            ]),
        }),
        assistant("I see the image"),
    ];
    let result = summarize(&provider, "chat-7", messages);
    assert_eq!(
        result.summary.to_string_lossy(),
        "User discussed combat system design"
    );
    assert_eq!(provider.chats.borrow().len(), 1);
}

// --- summarizeAndUpdateProfile -------------------------------------------------------------------

#[test]
fn calls_summarize_then_updates_profile_store() {
    let (provider, store) = (provider(VALID_SUMMARY), Rc::new(Store::default()));
    let messages = vec![
        user("Let's discuss shaders"),
        assistant("Sure, let's start with vertex shaders"),
    ];
    let result = summarize_and_update(&provider, &store, "chat-10", messages);

    assert_eq!(
        result.summary.to_string_lossy(),
        "User discussed combat system design"
    );
    assert_eq!(
        *store.updates.borrow(),
        vec![(
            "chat-10".to_owned(),
            "User discussed combat system design\n\nOpen items: Implement DamageCalculator"
                .to_owned(),
            strings(&["Implement DamageCalculator"]),
            strings(&["combat", "ECS"]),
        )]
    );
}

#[test]
fn does_not_update_profile_when_summary_is_empty() {
    let (provider, store) = (provider(VALID_SUMMARY), Rc::new(Store::default()));
    let result = summarize_and_update(&provider, &store, "chat-11", Vec::new());
    assert_eq!(result.summary.to_string_lossy(), "");
    assert!(store.updates.borrow().is_empty());
}

#[test]
fn returns_summary_even_when_profile_update_fails() {
    let (provider, store) = (provider(VALID_SUMMARY), Rc::new(Store::default()));
    store.fail.set(true);
    let result = summarize_and_update(&provider, &store, "chat-12", vec![user("Hello")]);
    assert_eq!(
        result.summary.to_string_lossy(),
        "User discussed combat system design"
    );
    assert_eq!(result.topics, strings(&["combat", "ECS"]));
}

// --- the summary call is billed ------------------------------------------------------------------

fn pruning_messages() -> Vec<ConversationMessage> {
    vec![
        user("When should the apple trees be pruned?"),
        assistant("Late winter, before the buds open."),
    ]
}

#[test]
fn a_summary_reply_with_usage_reaches_the_counters_and_books_one_ledger_row_under_daemon() {
    let harness = Harness::install();
    let reply = response(ORCHARD_SUMMARY, usage(4200.0, 380.0), None);
    let provider = Scripted::new("deepseek", vec![Ok(reply)]);
    let result = summarize(&provider, "chat-1", pruning_messages());

    assert_eq!(result.summary.to_string_lossy(), ORCHARD);
    assert_eq!(provider.chats.borrow().len(), 1);
    assert_eq!(harness.counted(), counted(4200, 380, 4580));
    let booked = harness.booked.borrow();
    assert_eq!(booked.len(), 1);
    let row = &booked[0];
    assert_eq!(row.source, BudgetSource::Daemon);
    assert_eq!(
        row.metadata.trigger_name.as_deref(),
        Some("session-summary")
    );
    assert_eq!(row.metadata.tokens_in, Some(4200.0));
    assert_eq!(row.metadata.tokens_out, Some(380.0));
    assert!(row.amount > 0.0);
    let priced = CacheableTokenUsage {
        input_tokens: 4200.0,
        output_tokens: 380.0,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
        model: None,
    };
    assert_eq!(row.amount, estimate_cost_with_cache(&priced, "deepseek"));
    harness.uninstall();
}

#[test]
fn a_reply_from_a_free_model_is_counted_but_books_no_cost_row() {
    let harness = Harness::install();
    let reply = response(
        ORCHARD_SUMMARY,
        usage(3000.0, 250.0),
        Some(("opencode", Some("glm-5.3-free"))),
    );
    let provider = Scripted::new("opencode", vec![Ok(reply)]);
    let result = summarize(&provider, "chat-1", pruning_messages());

    assert_eq!(result.summary.to_string_lossy(), ORCHARD);
    assert_eq!(harness.counted(), counted(3000, 250, 3250));
    assert!(harness.booked.borrow().is_empty());
    harness.uninstall();
}

#[test]
fn a_reply_without_usage_books_nothing_counts_nothing_and_says_so() {
    logs();
    let harness = Harness::install();
    let mut reply = response(ORCHARD_SUMMARY, usage(0.0, 0.0), None);
    reply.usage = None;
    let provider = Scripted::new("deepseek", vec![Ok(reply)]);
    let result = summarize(&provider, "chat-1", pruning_messages());

    assert_eq!(result.summary.to_string_lossy(), ORCHARD);
    assert!(harness.booked.borrow().is_empty());
    assert_eq!(harness.counted(), counted(0, 0, 0));
    // Only this reply has no usage field at all.
    let meta = |name: &str, value: &str| {
        get_log_ring_buffer().iter().any(|l| {
            l.level == sb_log::Level::Warn
                && l.message.to_string_lossy()
                    == "Provider call usage not measured — nothing billed for this call"
                && l.meta.as_ref().is_some_and(|m| {
                    m.get(name) == Some(&Value::from(value))
                        && m.get("purpose") == Some(&Value::from("session-summary"))
                        && m.get("reason")
                            == Some(&Value::from("the provider returned no usage field"))
                })
        })
    };
    assert!(meta("provider", "deepseek"));
    harness.uninstall();
}
