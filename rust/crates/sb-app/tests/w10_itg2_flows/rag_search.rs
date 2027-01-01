//! `rag-search.test.ts`.

use std::cell::RefCell;
use std::rc::Rc;

use sb_agent::agents::orchestrator::Orchestrator;
use sb_contracts::AppError;
use sb_contracts::rag::types::{
    BaseChunk, ChunkBody, ChunkKind, ChunkOf, CodeFields, SearchOptions, SearchResult,
};
use sb_js::JsString;
use sb_js::json::Object;
use sb_testkit::tests::helpers::mock_channel::{
    MockChannelAdapter, MockChannelOverrides, create_mock_telegram_channel,
};
use sb_testkit::tests::helpers::mock_provider::{MockAiProvider, MockResponse};
use sb_tools::agents::tools::code_search::CodeSearchTool;
use sb_tools::agents::tools::file_read::FileReadTool;

use super::support::*;

#[allow(clippy::too_many_arguments)]
fn result(
    id: &str,
    kind: &str,
    content: &str,
    file_path: &str,
    lines: (f64, f64),
    symbol: Option<&str>,
    namespace: Option<&str>,
    scores: [f64; 3],
) -> SearchResult {
    SearchResult {
        chunk: ChunkOf {
            base: BaseChunk {
                id: id.to_owned(),
                content: js(content),
                content_hash: format!("hash-{id}"),
                file_content_hash: None,
                file_path: file_path.to_owned(),
                indexed_at: sb_rt::date_now(),
                embedding: None,
                read_from: Object::new(),
            },
            body: ChunkBody::Code(CodeFields {
                kind: ChunkKind::from(kind),
                start_line: lines.0,
                end_line: lines.1,
                symbol: symbol.map(js),
                parent_symbol: None,
                namespace: namespace.map(js),
                language: "csharp".to_owned(),
                access_modifier: None,
                type_parameters: None,
            }),
        },
        vector_score: scores[0],
        rerank_score: Some(scores[1]),
        final_score: scores[2],
        matched_keywords: None,
        match_explanation: None,
    }
}

/// `createMockSearchResults(query, count)`.
fn results(query: &JsString, count: usize) -> Vec<SearchResult> {
    let query = query.to_string_lossy();
    let name: String = query.split_whitespace().collect();
    let kinds = ["class", "method", "property", "field"];
    (0..count)
        .map(|i| {
            let n = i as f64;
            let mut found = result(
                &format!("chunk-{i}"),
                kinds[i % kinds.len()],
                &format!("// {query} related code {i}\npublic class {name}{i} {{ }}"),
                &format!("/project/Assets/Scripts/{name}{i}.cs"),
                (n * 10.0 + 1.0, n * 10.0 + 10.0),
                Some(&format!("{name}{i}")),
                Some("Game"),
                [0.9 - n * 0.05, 0.85 - n * 0.03, 0.88 - n * 0.04],
            );
            found.matched_keywords = Some(query.split(' ').map(js).collect());
            found.match_explanation = Some(js(&format!("Matches {query}")));
            found
        })
        .collect()
}

struct Flow {
    channel: Rc<MockChannelAdapter>,
    provider: Rc<MockAiProvider>,
    rag: Rc<Rag>,
    _project: Project,
    _orchestrator: Rc<Orchestrator>,
}

async fn before_each() -> Flow {
    let project = Project::new();
    let channel = create_mock_telegram_channel(MockChannelOverrides::default());
    let provider = provider();
    let rag = Rag::new(|query| results(query, 5), stats(50.0, 250.0));
    let setup = Setup {
        tools: vec![
            Rc::new(CodeSearchTool::new(rag.clone())),
            Rc::new(FileReadTool),
        ],
        rag: Some(rag.clone()),
        ..Setup::default()
    };
    let orchestrator = connected(&provider, &channel, &project, setup).await;
    Flow {
        channel,
        provider,
        rag,
        _project: project,
        _orchestrator: orchestrator,
    }
}

impl Flow {
    /// `toHaveBeenCalledWith(query, expect.objectContaining(...))`: some call.
    fn searched(&self, query: &str, matches: impl Fn(&SearchOptions) -> bool) -> bool {
        self.rag
            .search_spy
            .calls()
            .iter()
            .any(|(asked, options)| *asked == js(query) && options.as_ref().is_some_and(&matches))
    }

    fn found_once(&self, found: Vec<SearchResult>) {
        self.rag.search_spy.mock_resolved_value_once(Ok(found));
    }

    fn searches_then(&self, input: &[(&str, &str)], limit: Option<f64>, answer: &str) {
        let tool_call = match limit {
            Some(limit) => call_limited("tool-1", "code_search", input, limit),
            None => call("tool-1", "code_search", input),
        };
        self.provider
            .simulate_tool_call_flow(vec![tool_call], answer, None);
    }
}

mod basic_rag_search_flow {
    use super::*;

    #[test]
    fn should_execute_code_search_and_return_semantic_results() {
        run(async {
            let f = before_each().await;
            f.searches_then(
                &[("query", "damage calculation")],
                Some(5.0),
                "I found 5 results for damage calculation. The main logic is in the Combat system.",
            );

            say(&f.channel, "chat-rag-1", "How is damage calculated?").await;

            assert!(f.searched("damage calculation", |o| o.top_k == Some(5.0)));
            f.provider.assert_tool_called("code_search").unwrap();
            assert!(has_markdown(&f.channel, "damage calculation"));
        });
    }

    #[test]
    fn should_search_with_kind_filter_when_specified() {
        run(async {
            let f = before_each().await;
            f.searches_then(
                &[("query", "player controller"), ("kind", "class")],
                Some(8.0),
                "Found PlayerController class in the project.",
            );

            say(&f.channel, "chat-rag-kind", "Find PlayerController class").await;

            assert!(f.searched("player controller", |o| {
                o.kinds == Some(vec![ChunkKind::from("class")]) && o.top_k == Some(8.0)
            }));
        });
    }

    #[test]
    fn should_search_with_file_pattern_filter_when_specified() {
        run(async {
            let f = before_each().await;
            f.searches_then(
                &[("query", "combat system"), ("file_pattern", "**/Combat/**")],
                Some(10.0),
                "Found combat system components in Combat folder.",
            );

            say(
                &f.channel,
                "chat-rag-pattern",
                "Search combat system in Combat folder",
            )
            .await;

            assert!(f.searched("combat system", |o| {
                o.file_pattern == Some(js("**/Combat/**")) && o.top_k == Some(10.0)
            }));
        });
    }
}

mod reranking_and_scoring {
    use super::*;

    #[test]
    fn should_return_reranked_results_with_final_scores() {
        run(async {
            let f = before_each().await;
            f.found_once(vec![
                result(
                    "chunk-1",
                    "method",
                    "public int CalculateDamage() { return baseDamage; }",
                    "/project/Assets/Scripts/Combat/DamageCalculator.cs",
                    (10.0, 15.0),
                    Some("CalculateDamage"),
                    None,
                    [0.95, 0.92, 0.94],
                ),
                result(
                    "chunk-2",
                    "class",
                    "public class DamageSystem { }",
                    "/project/Assets/Scripts/Combat/DamageSystem.cs",
                    (1.0, 20.0),
                    Some("DamageSystem"),
                    None,
                    [0.88, 0.85, 0.87],
                ),
            ]);
            f.searches_then(
                &[("query", "damage calculation")],
                None,
                "Found damage calculation methods with scores 94% and 87%.",
            );

            say(
                &f.channel,
                "chat-rag-rerank",
                "Find damage calculation code",
            )
            .await;

            f.provider.assert_tool_called("code_search").unwrap();
            let markdown = last_markdown(&f.channel, "chat-rag-rerank");
            // `/\d+% match|score/i`.
            let lower = markdown.to_lowercase();
            let percent = lower.match_indices("% match").any(|(at, _)| {
                lower
                    .get(..at)
                    .is_some_and(|before| before.ends_with(|c: char| c.is_ascii_digit()))
            });
            assert!(percent || lower.contains("score"), "{markdown}");
        });
    }

    #[test]
    fn should_apply_minimum_score_threshold() {
        run(async {
            let f = before_each().await;
            let scored = |id: &str, content: &str, path: &str, score: f64| {
                result(
                    id,
                    "method",
                    content,
                    path,
                    (1.0, 5.0),
                    None,
                    None,
                    [score; 3],
                )
            };
            f.found_once(vec![
                scored(
                    "high-score",
                    "public void HighRelevance() { }",
                    "/project/A.cs",
                    0.9,
                ),
                scored(
                    "low-score",
                    "public void LowRelevance() { }",
                    "/project/B.cs",
                    0.3,
                ),
            ]);
            f.searches_then(
                &[("query", "test query")],
                Some(10.0),
                "Found relevant results.",
            );

            say(&f.channel, "chat-rag-threshold", "Search with threshold").await;

            assert!(f.rag.search_spy.call_count() > 0);
        });
    }
}

mod context_integration_with_llm {
    use super::*;

    #[test]
    fn should_inject_rag_context_into_llm_system_prompt() {
        run(async {
            let f = before_each().await;
            f.provider
                .register_response_handler("rag-context-check", |input| {
                    let physics = input
                        .messages
                        .iter()
                        .any(|m| m.role() == "user" && string_content(m).contains("physics"));
                    if !physics {
                        return Ok(None);
                    }
                    let scripted = asks(
                        "Searching for physics code...",
                        call("tool-1", "code_search", &[("query", "physics")]),
                    );
                    Ok(Some(scripted.over(MockResponse {
                        text: js(""),
                        tool_calls: Vec::new(),
                        stop_reason: Stop::EndTurn,
                        usage: Default::default(),
                    })))
                });
            f.provider
                .queue_response(says("Found physics components in your project."));

            say(&f.channel, "chat-rag-context", "How does physics work?").await;

            assert!(f.rag.search_spy.call_count() > 0);
        });
    }

    #[test]
    fn should_format_rag_results_for_llm_context() {
        run(async {
            let f = before_each().await;
            f.found_once(results(&js("damage formula"), 2));
            f.searches_then(
                &[("query", "damage formula")],
                None,
                "The damage formula uses attack power minus half the armor value.",
            );

            say(&f.channel, "chat-rag-format", "What's the damage formula?").await;

            assert!(f.searched("damage formula", |_| true));
            f.provider.assert_tool_called("code_search").unwrap();
        });
    }
}

mod rag_tool_error_handling {
    use super::*;

    #[test]
    fn should_handle_empty_search_results_gracefully() {
        use sb_contracts::agents::providers::provider_core_interface::{
            ConversationMessage, MessageContent, UserContent,
        };
        run(async {
            let f = before_each().await;
            f.found_once(Vec::new());
            f.searches_then(
                &[("query", "nonexistent concept")],
                None,
                "I couldn't find any code matching 'nonexistent concept'. Try a different search term.",
            );

            say(&f.channel, "chat-rag-empty", "Find nonexistent concept").await;

            let told = f.provider.interactions().iter().any(|i| {
                i.messages.iter().any(|m| {
                    matches!(m, ConversationMessage::User(user) if matches!(&user.content,
                        UserContent::Blocks(blocks) if blocks
                            .iter()
                            .any(|b| matches!(b, MessageContent::ToolResult { .. }))))
                })
            });
            assert!(told);
        });
    }

    #[test]
    fn should_handle_rag_pipeline_errors() {
        run(async {
            let f = before_each().await;
            f.rag
                .search_spy
                .mock_resolved_value_once(Err(AppError::new("Vector store unavailable")));
            f.searches_then(
                &[("query", "test")],
                None,
                "Sorry, the code search is temporarily unavailable.",
            );

            say(&f.channel, "chat-rag-error", "Search for something").await;

            assert!(f.rag.search_spy.call_count() > 0);
        });
    }
}

mod complex_rag_scenarios {
    use super::*;

    #[test]
    fn should_combine_rag_search_with_file_read_for_detailed_view() {
        run(async {
            let f = before_each().await;
            f.found_once(vec![result(
                "chunk-1",
                "class",
                "public class InventorySystem { /* ... */ }",
                "/project/Assets/Scripts/Inventory/InventorySystem.cs",
                (1.0, 50.0),
                Some("InventorySystem"),
                None,
                [0.92, 0.9, 0.91],
            )]);
            f.provider.queue_responses([
                asks(
                    "Let me search for the inventory system...",
                    call(
                        "tool-1",
                        "code_search",
                        &[("query", "inventory management")],
                    ),
                ),
                asks(
                    "Found it! Let me read the full file...",
                    call(
                        "tool-2",
                        "file_read",
                        &[("path", "Assets/Scripts/Inventory/InventorySystem.cs")],
                    ),
                ),
                says("Here's the complete InventorySystem implementation."),
            ]);

            say(
                &f.channel,
                "chat-rag-complex",
                "Show me the inventory system",
            )
            .await;

            f.provider.assert_tool_called("code_search").unwrap();
            f.provider.assert_tool_called("file_read").unwrap();
            let calls = f.provider.get_all_tool_calls();
            let read = calls.iter().find(|c| c.name == "file_read").unwrap();
            assert!(input_of(read, "path").contains("Inventory"));
        });
    }

    #[test]
    fn should_handle_multiple_related_rag_searches_in_one_conversation() {
        run(async {
            let f = before_each().await;
            let queries: Rc<RefCell<Vec<JsString>>> = Rc::default();
            let seen = queries.clone();
            f.rag.search_spy.mock_implementation(move |(query, _)| {
                seen.borrow_mut().push(query.clone());
                let found = results(query, 3);
                Box::pin(std::future::ready(Ok(found)))
            });

            for (id, query, reply, text) in [
                (
                    "tool-1",
                    "combat system",
                    "Searching for combat system...",
                    "Find combat system",
                ),
                (
                    "tool-2",
                    "damage calculation",
                    "Now searching for damage calculation...",
                    "How is damage calculated?",
                ),
            ] {
                f.provider
                    .queue_response(says("Plan: search the codebase, then answer."));
                f.provider
                    .queue_response(asks(reply, call(id, "code_search", &[("query", query)])));
                say(&f.channel, "chat-rag-multi-1", text).await;
            }

            let queries = queries.borrow();
            assert!(queries.contains(&js("combat system")));
            assert!(queries.contains(&js("damage calculation")));
            assert!(queries.len() >= 2);
        });
    }

    #[test]
    fn should_respect_rag_search_limits() {
        run(async {
            let f = before_each().await;
            f.searches_then(
                &[("query", "player")],
                Some(3.0),
                "Found top 3 player-related results.",
            );

            say(
                &f.channel,
                "chat-rag-limit",
                "Find player code (max 3 results)",
            )
            .await;

            assert!(f.searched("player", |o| o.top_k == Some(3.0)));
        });
    }
}
