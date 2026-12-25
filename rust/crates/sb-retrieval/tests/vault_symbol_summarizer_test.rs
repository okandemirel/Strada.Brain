//! `src/vault/symbol-summarizer.test.ts` and `symbol-summarizer-usage.test.ts`.

#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
#[path = "../../sb-budget/tests/common/ledger.rs"]
mod ledger;

use std::cell::RefCell;
use std::rc::Rc;

use async_trait::async_trait;
use ledger::{Harness, Scripted, counted, response, usage};
use sb_budget::budget::budget_types::BudgetSource;
use sb_budget::budget::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_retrieval::vault::symbol_summarizer::{SymbolInfo, summarize_symbol};

struct Call {
    system: JsString,
    messages: Vec<ConversationMessage>,
    tools: Vec<ToolDefinition>,
    had_options: bool,
}

/// A provider that records what it was asked and gives one answer.
struct Mock {
    name: &'static str,
    answer: Result<ProviderResponse, AppError>,
    calls: RefCell<Vec<Call>>,
}

impl Mock {
    fn new(name: &'static str, answer: Result<ProviderResponse, AppError>) -> Rc<Self> {
        Rc::new(Self {
            name,
            answer,
            calls: RefCell::default(),
        })
    }

    fn says(text: &str) -> Rc<Self> {
        Self::new("mock", Ok(response(text, usage(10.0, 5.0), None)))
    }

    /// The content of the first message of the first call.
    fn prompt(&self) -> String {
        let calls = self.calls.borrow();
        let ConversationMessage::User(message) = &calls[0].messages[0] else {
            panic!("not a user message");
        };
        let UserContent::Text(text) = &message.content else {
            panic!("not text");
        };
        text.to_string_lossy()
    }
}

#[async_trait(?Send)]
impl IAIProvider for Mock {
    fn name(&self) -> String {
        self.name.to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.calls.borrow_mut().push(Call {
            system: system_prompt.clone(),
            messages,
            tools,
            had_options: options.is_some(),
        });
        self.answer.clone()
    }
}

fn symbol(name: &str, path: &str) -> SymbolInfo {
    SymbolInfo {
        name: name.to_owned(),
        kind: "class".to_owned(),
        path: path.to_owned(),
        start_line: 1.0,
        end_line: 3.0,
    }
}

const PLAYER_FILE: &str = "namespace Game {\n  public class Player { }\n}";

async fn summarize(
    provider: Rc<dyn IAIProvider>,
    symbol: &SymbolInfo,
    file: String,
) -> Option<String> {
    summarize_symbol(provider, symbol, move |_| {
        let read: LocalFuture<'static, Result<JsString, AppError>> =
            Box::pin(async move { Ok(JsString::from(file.as_str())) });
        read
    })
    .await
    .unwrap()
    .map(|s| s.to_string_lossy())
}

/// The `summarizeSymbol` cases of the first file, on the `Player` symbol.
async fn player(provider: Rc<Mock>, file: &str) -> Option<String> {
    let symbol = symbol("Player", "Assets/Scripts/Player.cs");
    summarize(provider, &symbol, file.to_owned()).await
}

#[test]
fn returns_the_llm_response_trimmed() {
    sb_rt::run(async {
        let provider = Mock::says("  Manages player movement and input.  ");
        let result = player(provider.clone(), PLAYER_FILE).await;
        assert_eq!(
            result.as_deref(),
            Some("Manages player movement and input.")
        );
        assert!(provider.prompt().contains("class `Player`"));
        let calls = provider.calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].system, JsString::new());
        assert_eq!(calls[0].messages.len(), 1);
        assert!(calls[0].tools.is_empty());
        assert!(!calls[0].had_options);
    })
    .unwrap();
}

#[test]
fn truncates_the_llm_response_to_300_chars() {
    sb_rt::run(async {
        let provider = Mock::says(&"a".repeat(500));
        let result = player(provider, PLAYER_FILE).await;
        assert_eq!(sb_js::len16(&result.unwrap()), 300);
    })
    .unwrap();
}

#[test]
fn returns_nothing_when_the_file_content_is_empty() {
    sb_rt::run(async {
        let provider = Mock::says("ignored");
        assert_eq!(player(provider.clone(), "").await, None);
        assert!(provider.calls.borrow().is_empty());
    })
    .unwrap();
}

#[test]
fn returns_nothing_on_llm_failure() {
    sb_rt::run(async {
        let provider = Mock::new("mock", Err(AppError::new("timeout")));
        assert_eq!(player(provider, PLAYER_FILE).await, None);
    })
    .unwrap();
}

#[test]
fn caps_content_at_4000_chars() {
    sb_rt::run(async {
        let provider = Mock::says("ok");
        player(provider.clone(), &"x".repeat(10000)).await;
        // The prompt's prefix and 4000 chars.
        assert!(sb_js::len16(&provider.prompt()) <= 4000 + 100);
    })
    .unwrap();
}

// -- the call is billed -------------------------------------------------------------------------

const REPLY: &str = "Predicts the next high tide.";

async fn tide(provider: Rc<dyn IAIProvider>) -> Option<String> {
    let symbol = symbol("TideTable", "src/harbor/tide-table.ts");
    let file = "class TideTable {\n  next(): number { return 4; }\n}";
    summarize(provider, &symbol, file.to_owned()).await
}

#[test]
fn a_reply_with_usage_is_counted_and_booked_under_chat() {
    sb_rt::run(async {
        let harness = Harness::install();
        let provider = Scripted::new(
            "deepseek",
            vec![Ok(response(REPLY, usage(640.0, 40.0), None))],
        );
        assert_eq!(tide(provider.clone()).await.as_deref(), Some(REPLY));
        assert_eq!(provider.chats.borrow().len(), 1);
        assert_eq!(harness.counted(), counted(640, 40, 680));
        {
            let booked = harness.booked.borrow();
            assert_eq!(booked.len(), 1);
            let row = &booked[0];
            assert_eq!(row.source, BudgetSource::Chat);
            assert_eq!(
                row.metadata.trigger_name.as_deref(),
                Some("vault-symbol-summary")
            );
            assert_eq!(row.metadata.tokens_in, Some(640.0));
            assert_eq!(row.metadata.tokens_out, Some(40.0));
            assert!(row.amount > 0.0);
            let estimate = estimate_cost_with_cache(
                &CacheableTokenUsage {
                    input_tokens: 640.0,
                    output_tokens: 40.0,
                    cache_creation_input_tokens: None,
                    cache_read_input_tokens: None,
                    model: None,
                },
                "deepseek",
            );
            assert_eq!(row.amount, estimate);
        }
        harness.uninstall();
    })
    .unwrap();
}

#[test]
fn a_reply_from_a_free_model_is_counted_but_books_no_row() {
    sb_rt::run(async {
        let harness = Harness::install();
        let provider = Mock::new(
            "opencode",
            Ok(response(
                REPLY,
                usage(640.0, 40.0),
                Some(("opencode", Some("glm-5.3-free"))),
            )),
        );
        assert_eq!(tide(provider).await.as_deref(), Some(REPLY));
        assert_eq!(harness.counted(), counted(640, 40, 680));
        assert!(harness.booked.borrow().is_empty());
        harness.uninstall();
    })
    .unwrap();
}

#[test]
fn a_reply_without_usage_books_nothing_and_says_so() {
    let logs = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("debug", &logs.join("test.log")).unwrap();
    sb_rt::run(async {
        let harness = Harness::install();
        let mut reply = response(REPLY, usage(0.0, 0.0), None);
        reply.usage = None;
        let provider = Scripted::new("deepseek", vec![Ok(reply)]);
        assert_eq!(tide(provider).await.as_deref(), Some(REPLY));
        assert!(harness.booked.borrow().is_empty());
        assert_eq!(harness.counted(), counted(0, 0, 0));
        harness.uninstall();
    })
    .unwrap();

    let entries = sb_log::get_log_ring_buffer();
    let warned = entries.iter().any(|e| {
        let meta = |key: &str| {
            let value = e.meta.as_ref().and_then(|m| m.get(key));
            value.map(|v| sb_js::json::stringify(v).unwrap())
        };
        e.level.name() == "warn"
            && e.message.to_string_lossy()
                == "Provider call usage not measured — nothing billed for this call"
            && meta("purpose").as_deref() == Some("\"vault-symbol-summary\"")
            && meta("provider").as_deref() == Some("\"deepseek\"")
    });
    assert!(warned);
}
