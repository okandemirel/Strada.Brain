//! `orchestrator.test.ts`: the PAOR state machine and its whole-run cases, the metrics
//! recorder, mid-run re-retrieval, the provider failure circuit breaker and the admission.

#![allow(clippy::unwrap_used, clippy::unimplemented)]

mod ag2_main_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ag2_main_support::memory::Memory;
use ag2_main_support::*;
use sb_agent::agents::orchestrator::ComplexityThreshold;
use sb_agent::agents::orchestrator::{
    Orchestrator, OrchestratorChannel, OrchestratorOptions, SupervisorAdmissionDecision,
    SupervisorAdmissionRequest,
};
use sb_config::config::config_types::defaults::DEFAULT_TASK_CONFIG;
use sb_config::config::config_types::types::memory::ReRetrievalConfig;
use sb_config::config::config_types::types::tasks::TaskConfig;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderResponse, StopReason, UserContent,
};
use sb_contracts::agents::supervisor::supervisor_types::WorkspacePolicy;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelInteractive, IChannelSender, IChannelStreaming,
    SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline, IndexProjectOptions};
use sb_contracts::rag::types::{
    ContextBudget, EmbeddingBatch, EmbeddingUsage, IndexingStats, SearchOptions, SearchResult,
};
use sb_contracts::supervisor::supervisor_types::{SupervisorContext, SupervisorResult};
use sb_contracts::traits::NodeSupervisor;
use sb_js::JsString;
use sb_records::metrics::metrics_recorder::{MetricsRecorder, MetricsWriter};
use sb_records::metrics::metrics_types::{CompletionStatus, RetrievalMetric, TaskMetric, TaskType};
use sb_records::store_error::StoreError;

// ── stand-ins ─────────────────────────────────────────────────────────────

/// What `endTask` writes: the original spies on the recorder, here the real one writes to this.
#[derive(Default)]
struct Written(RefCell<Vec<TaskMetric>>);

impl MetricsWriter for Written {
    fn record_task_metric(&self, metric: &TaskMetric) -> Result<(), StoreError> {
        self.0.borrow_mut().push(metric.clone());
        Ok(())
    }
    fn record_retrieval_metric(&self, _: &RetrievalMetric) -> Result<(), StoreError> {
        Ok(())
    }
}

impl Written {
    fn only(&self) -> TaskMetric {
        let written = self.0.borrow();
        assert_eq!(written.len(), 1, "{written:?}");
        written[0].clone()
    }
}

fn recorder() -> (Rc<MetricsRecorder>, Rc<Written>) {
    let written = Rc::new(Written::default());
    (Rc::new(MetricsRecorder::new(written.clone())), written)
}

struct Rag;

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for Rag {
    async fn search(
        &self,
        _: &JsString,
        _: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        Ok(Vec::new())
    }
    fn format_context(
        &self,
        _: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        Ok(js(""))
    }
    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        unimplemented!()
    }
    async fn initialize(&self) -> Result<(), AppError> {
        unimplemented!()
    }
    async fn shutdown(&self) -> Result<(), AppError> {
        unimplemented!()
    }
    async fn index_file(&self, _: &str, _: &str) -> Result<f64, AppError> {
        unimplemented!()
    }
    async fn remove_file(&self, _: &str) -> Result<(), AppError> {
        unimplemented!()
    }
    async fn index_project(
        &self,
        _: &str,
        _: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        unimplemented!()
    }
}

/// Answers `[1,0,0]` twice, then `[0,1,0]`.
#[derive(Default)]
struct Embedding(Cell<u32>);

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Embedding {
    fn name(&self) -> String {
        "mock".to_owned()
    }
    fn dimensions(&self) -> f64 {
        3.0
    }
    async fn embed(&self, _: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.0.set(self.0.get() + 1);
        let vector = if self.0.get() <= 2 {
            vec![1.0, 0.0, 0.0]
        } else {
            vec![0.0, 1.0, 0.0]
        };
        Ok(EmbeddingBatch {
            embeddings: vec![vector],
            usage: EmbeddingUsage {
                total_tokens: 10.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

/// A channel that can also stream, as the original's streaming mock channel can.
struct Streaming(Rc<Chan>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for Streaming {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.0.send_text(chat_id, text).await
    }
    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.0.send_markdown(chat_id, markdown, options).await
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Streaming {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        self.0.request_confirmation(req).await
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelStreaming for Streaming {
    async fn start_streaming_message(&self, _: &str) -> Result<Option<String>, AppError> {
        Ok(Some("stream-id-1".to_owned()))
    }
    async fn update_streaming_message(
        &self,
        _: &str,
        _: &str,
        _: &JsString,
    ) -> Result<(), AppError> {
        Ok(())
    }
    async fn finalize_streaming_message(
        &self,
        _: &str,
        _: &str,
        _: &JsString,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl Channel for Streaming {
    fn streaming(&self) -> Option<&dyn IChannelStreaming> {
        Some(self)
    }
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

// ── helpers ───────────────────────────────────────────────────────────────

/// The fixture's options with `requireConfirmation: false` and these tools.
fn unconfirmed(fx: &Fixture, tools: Vec<Rc<dyn ITool>>) -> OrchestratorOptions {
    let mut options = fx.options_with(tools);
    options.require_confirmation = false;
    options
}

fn read_only_tools(fx: &Fixture) -> Vec<Rc<dyn ITool>> {
    vec![fx.read.clone()]
}

fn build(options: OrchestratorOptions) -> Rc<Orchestrator> {
    Orchestrator::new(options).unwrap()
}

/// `createToolResponse(text, "file_read")`.
fn reads(id: &str, text: &str) -> Answer {
    uses(text, vec![call(id, "file_read", r#"{"path":"test.cs"}"#)])
}

fn errors(content: &str) -> Effect {
    let content = content.to_owned();
    Rc::new(move |_, _| {
        let mut failed = result(&content);
        failed.is_error = Some(true);
        Ok(failed)
    })
}

/// `{ content, isError: false }`.
fn succeeds(content: &str) -> Effect {
    let content = content.to_owned();
    Rc::new(move |_, _| {
        let mut done = result(&content);
        done.is_error = Some(false);
        Ok(done)
    })
}

/// `{ text: "", toolCalls: [], usage: 0/0/0 }`.
fn empty() -> Answer {
    answers(response_using("", Vec::new(), 0.0, 0.0))
}

/// An answer cut off by the output limit.
fn truncated(text: &str) -> Answer {
    let mut answer: ProviderResponse = response_using(text, Vec::new(), 100.0, 4096.0);
    answer.stop_reason = StopReason::MaxTokens;
    answers(answer)
}

fn markdown(fx: &Fixture, chat_id: &str) -> Vec<String> {
    let sent = fx.channel.markdowns.borrow();
    sent.iter()
        .filter(|m| m.0 == chat_id)
        .map(|m| m.1.clone())
        .collect()
}

fn daemon(chat_id: &str) -> Background {
    Background {
        channel_type: Some("daemon".to_owned()),
        ..chat(chat_id)
    }
}

fn tasks(epoch: f64, auto_continue: bool) -> TaskConfig {
    TaskConfig {
        background_epoch_max_iterations: epoch,
        background_auto_continue: auto_continue,
        ..DEFAULT_TASK_CONFIG
    }
}

fn re_retrieval(interval: f64) -> ReRetrievalConfig {
    ReRetrievalConfig {
        enabled: true,
        interval,
        topic_shift_enabled: false,
        topic_shift_threshold: 0.4,
        max_re_retrievals: 10.0,
        timeout_ms: 5000.0,
        memory_limit: 3.0,
        rag_top_k: 6.0,
    }
}

/// The options of a re-retrieval case.
fn remembering(
    fx: &Fixture,
    memory: &Rc<Memory>,
    config: ReRetrievalConfig,
) -> OrchestratorOptions {
    let mut options = unconfirmed(fx, read_only_tools(fx));
    options.memory_db_path = Some(format!("{}/memory.db", fx.path()));
    options.memory_manager = Some(memory.clone());
    options.re_retrieval_config = Some(config);
    options
}

fn finding(content: &'static str) -> Rc<Memory> {
    Rc::new(Memory {
        finds: Some(content),
        ..Memory::default()
    })
}

// ── PAOR state machine ────────────────────────────────────────────────────

/// injects planning prompt on first call
#[test]
fn injects_planning_prompt_on_first_call() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider
            .once(reads("tc1", "Plan:\n1. Read file\n2. Fix error"))
            .once(says("Done!"));
        say(&fx.orch(), "paor1", "Fix the error").await;
        let first = turn_context_of(&fx.provider.chat_call(0));
        assert!(first.contains("PLAN"), "{first}");
    });
}

/// transitions to reflecting after tool errors
#[test]
fn transitions_to_reflecting_after_tool_errors() {
    run(|| async {
        let fx = Fixture::new();
        let build_tool = MockTool::new("dotnet_build");
        build_tool.always(errors("error CS0103: 'Foo' does not exist"));
        fx.provider
            .once(says("Plan: 1. Build project"))
            .once(uses(
                "Building now.",
                vec![call("tc1", "dotnet_build", "{}")],
            ))
            .once(reads("tc2", "CONTINUE - let me try a different fix"))
            .always(says("Fixed!"));
        let tools: Vec<Rc<dyn ITool>> = vec![fx.read.clone(), fx.write.clone(), build_tool];
        let orch = build(unconfirmed(&fx, tools));
        say(&orch, "paor2", "Build the project").await;

        let reflection = fx.provider.chat_call(2);
        assert!(
            reflection.system.contains("Reflection Phase")
                || all_text(&reflection).contains("Reflection Phase")
        );
        assert!(fx.provider.chat_count() >= 3);
    });
}

/// does not allow reflection to finish while failures remain unverified
#[test]
fn does_not_allow_reflection_to_finish_while_failures_remain_unverified() {
    run(|| async {
        let fx = Fixture::new();
        let build_tool = MockTool::new("dotnet_build");
        build_tool.once(errors("Build failed: error CS0103"));
        build_tool.always(succeeds("Build succeeded"));
        fx.provider
            .once(says("Plan: 1. Reproduce 2. Fix 3. Verify"))
            .once(uses(
                "Reproducing the failure.",
                vec![call("tc-build-1", "dotnet_build", "{}")],
            ))
            .once(says("Patch applied.\n**DONE**"))
            .once(uses("", vec![call("tc-build-2", "dotnet_build", "{}")]))
            .once(says("Verified clean."))
            .always(says(
                r#"{"decision":"approve","summary":"Completion review passed after a clean verification.","findings":[],"requiredActions":[],"reviews":{"security":"clean","code":"clean","simplify":"clean"},"logStatus":"clean"}"#,
            ));
        let orch = build(unconfirmed(&fx, vec![build_tool]));
        say(&orch, "paor-done-gate", "Fix the failing build").await;

        let gate = fx.provider.chats().iter().any(|c| {
            c.messages.iter().any(|m| {
                matches!(m, ConversationMessage::User(u) if matches!(&u.content, UserContent::Text(t)
                    if {
                        let t = t.to_string_lossy();
                        t.contains("[VERIFIER PIPELINE]")
                            || t.contains("[TARGETED VERIFICATION REQUIRED]")
                    }))
            })
        });
        assert!(gate);
        assert!(fx.provider.chat_count() >= 5);
    });
}

/// allows terminal failure reports to reach the user when the task remains unresolved
#[test]
fn allows_terminal_failure_reports_to_reach_the_user_when_the_task_remains_unresolved() {
    run(|| async {
        let fx = Fixture::new();
        let build_tool = MockTool::new("dotnet_build");
        build_tool.always(errors("Build timed out after 2 minutes"));
        let report =
            "This error requires manual intervention because the build timed out repeatedly.";
        fx.provider
            .once(says("Plan: build the project."))
            .once(uses(
                "Attempting build",
                vec![call("tc-build-1", "dotnet_build", "{}")],
            ))
            .once(says("**CONTINUE**"))
            .once(says(report));
        let orch = build(unconfirmed(&fx, vec![build_tool]));
        say(&orch, "paor-terminal-failure", "Build the project").await;

        assert_eq!(fx.provider.chat_count(), 4);
        assert!(markdown(&fx, "paor-terminal-failure").contains(&report.to_owned()));
    });
}

/// surfaces terminal failure reports directly from reflection when no decision marker is present
#[test]
fn surfaces_terminal_failure_reports_directly_from_reflection() {
    run(|| async {
        let fx = Fixture::new();
        fx.read.always(errors("File not found"));
        let report = "I couldn't find that file. Please check the path.";
        fx.provider
            .once(uses(
                "Let me read that file.",
                vec![call(
                    "tc-read-1",
                    "file_read",
                    r#"{"path":"Assets/Scripts/Missing.cs"}"#,
                )],
            ))
            .once(says(report));
        let orch = build(unconfirmed(&fx, read_only_tools(&fx)));
        say(&orch, "reflection-terminal-failure", "Read Missing.cs").await;

        assert_eq!(fx.provider.chat_count(), 2);
        assert!(markdown(&fx, "reflection-terminal-failure").contains(&report.to_owned()));
    });
}

/// keeps working when the reflection text still says the agent will analyze further
#[test]
fn keeps_working_when_the_reflection_text_still_says_the_agent_will_analyze_further() {
    run(|| async {
        let fx = Fixture::new();
        let build_tool = MockTool::new("dotnet_build");
        build_tool.always(errors("Build failed with unrecoverable project corruption"));
        let report = "This error requires manual intervention. The project file is corrupted and needs to be restored from version control or recreated.";
        fx.provider
            .once(says("Plan: fix the corrupted project."))
            .once(uses(
                "Attempting build",
                vec![call("tc-build-ongoing-1", "dotnet_build", "{}")],
            ))
            .once(says(
                "CONTINUE — the build failed, let me analyze the situation.",
            ))
            .once(says(report));
        let orch = build(unconfirmed(&fx, vec![build_tool]));
        say(
            &orch,
            "reflection-ongoing-analysis",
            "Fix the corrupted project",
        )
        .await;

        assert_eq!(fx.provider.chat_count(), 4);
        assert!(markdown(&fx, "reflection-ongoing-analysis").contains(&report.to_owned()));
    });
}

// ── metrics recorder ──────────────────────────────────────────────────────

/// should call startTask when processMessage begins
#[test]
fn starts_a_task_metric_when_processing_begins() {
    run(|| async {
        let fx = Fixture::new();
        let (metrics, written) = recorder();
        let held = written.clone();
        fx.provider.always(computed(move |_| {
            assert!(
                held.0.borrow().is_empty(),
                "not ended while the provider is asked"
            );
            response("Hello!", Vec::new())
        }));
        let mut options = unconfirmed(&fx, read_only_tools(&fx));
        options.metrics_recorder = Some(metrics);
        say(&build(options), "metrics1", "Hello").await;

        let metric = written.only();
        assert_eq!(metric.session_id, "metrics1");
        assert_eq!(metric.task_type, TaskType::Interactive);
    });
}

/// should call endTask with correct agentPhase on completion
#[test]
fn ends_the_task_metric_with_the_phase_of_completion() {
    run(|| async {
        let fx = Fixture::new();
        let (metrics, written) = recorder();
        let mut options = unconfirmed(&fx, read_only_tools(&fx));
        options.metrics_recorder = Some(metrics);
        say(&build(options), "metrics2", "Hello").await;
        // `agentPhase: "complete"` with `hitMaxIterations: false` is what writes a success.
        assert_eq!(written.only().completion_status, CompletionStatus::Success);
    });
}

/// should not throw when metricsRecorder is not provided
#[test]
fn does_not_fail_without_a_metrics_recorder() {
    run(|| async {
        let fx = Fixture::new();
        fx.orch()
            .handle_message(message("no-metrics", "Hello"))
            .await
            .unwrap();
    });
}

/// should call endTask in finally block on unexpected error
#[test]
fn ends_the_task_metric_after_an_unexpected_error() {
    run(|| async {
        let fx = Fixture::new();
        let bad = Provider::named("bad");
        bad.always(fails("API down"));
        *fx.manager.primary.borrow_mut() = bad.clone();
        *fx.manager.active.borrow_mut() = ("bad".to_owned(), "default".to_owned());
        let (metrics, written) = recorder();
        let mut options = unconfirmed(&fx, read_only_tools(&fx));
        options.metrics_recorder = Some(metrics);
        say(&build(options), "metrics-error", "Hello").await;

        assert!(bad.chat_count() >= 1);
        assert!(written.only().paor_iterations.is_finite());
    });
}

// ── memory re-retrieval ───────────────────────────────────────────────────

/// `tc-${Date.now()}` under the original's stopped clock: every call of a script has one id.
const ONE_ID: &str = "tc-0";

/// re-retrieval triggers after N iterations in interactive loop
#[test]
fn re_retrieves_after_n_iterations_in_the_interactive_loop() {
    run(|| async {
        let fx = Fixture::new();
        let memory = finding("refreshed memory");
        fx.provider
            .once(says("Plan: read file"))
            .once(reads(ONE_ID, "Reading the file."))
            .once(reads(ONE_ID, "CONTINUE - next step"))
            .once(reads(ONE_ID, "CONTINUE - another step"))
            .always(says("Done!"));
        let mut options = remembering(&fx, &memory, re_retrieval(2.0));
        options.rag_pipeline = Some(Rc::new(Rag));
        say(&build(options), "rr-test-1", "Test re-retrieval").await;
        assert!(memory.retrieved.get() > 1, "{}", memory.retrieved.get());
    });
}

/// re-retrieval triggers in background task loop
#[test]
fn re_retrieves_in_the_background_task_loop() {
    run(|| async {
        let fx = Fixture::new();
        let memory = finding("bg refreshed memory");
        let stage = r#"{"status":"clean","summary":"No issues found."}"#;
        fx.provider
            .once(says("Plan: run the three read steps."))
            .once(reads(ONE_ID, "Step 1"))
            .once(reads(ONE_ID, "Step 2"))
            .once(reads(ONE_ID, "Step 3"))
            .once(says("All steps succeeded.\n**DONE**"))
            .once(says(stage))
            .once(says(stage))
            .once(says(stage))
            .once(says(
                r#"{"decision":"approve","summary":"The read-only background analysis completed cleanly.","closureStatus":"verified","openInvestigations":[],"findings":[],"requiredActions":[],"reviews":{"security":"not_applicable","code":"clean","simplify":"clean"},"logStatus":"clean"}"#,
            ));
        let mut options = remembering(&fx, &memory, re_retrieval(2.0));
        options.rag_pipeline = Some(Rc::new(Rag));
        let orch = build(options);
        background(&orch, "Test background re-retrieval", chat("rr-bg-test")).await;
        assert!(memory.retrieved.get() > 1, "{}", memory.retrieved.get());
    });
}

/// re-retrieval failure does not break loop
#[test]
fn a_failed_re_retrieval_does_not_break_the_loop() {
    run(|| async {
        let fx = Fixture::new();
        let memory = Rc::new(Memory {
            finds: Some("initial memory"),
            fails_after_first: Some("DB crashed"),
            ..Memory::default()
        });
        fx.provider
            .once(reads(ONE_ID, "Plan"))
            .always(says("Done!"));
        let orch = build(remembering(&fx, &memory, re_retrieval(1.0)));
        orch.handle_message(message("rr-fail-test", "Test failure recovery"))
            .await
            .unwrap();
        // The failing re-retrieval was made.
        assert!(memory.retrieved.get() > 1, "{}", memory.retrieved.get());
    });
}

/// instinct retrieval added to background task
///
/// The original spies on a retriever; here the real one reads the instinct store, and what it
/// finds reaching the model is what shows it was asked.
#[test]
fn a_background_task_retrieves_instincts() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider.always(says("Done"));
        let memory = Rc::new(Memory::default());
        let mut options = unconfirmed(&fx, read_only_tools(&fx));
        options.memory_db_path = Some(format!("{}/memory.db", fx.path()));
        options.memory_manager = Some(memory);
        options.instinct_retriever = Some(instincts::retriever(
            &fx,
            &[("instinct_bg_1", "Test bg instincts", 0.95)],
        ));
        background(&build(options), "Test bg instincts", chat("rr-instinct-bg")).await;
        let asked = fx.provider.chats().iter().any(|c| {
            c.system.contains(instincts::ACTION) || all_text(c).contains(instincts::ACTION)
        });
        assert!(asked);
    });
}

/// topic shift triggers early re-retrieval
#[test]
fn a_topic_shift_triggers_an_early_re_retrieval() {
    run(|| async {
        let fx = Fixture::new();
        let memory = finding("topic memory");
        let embedding = Rc::new(Embedding::default());
        fx.provider
            .once(reads(ONE_ID, "Plan"))
            .once(reads(ONE_ID, "Step 2"))
            .always(says("Done!"));
        let mut config = re_retrieval(100.0);
        config.topic_shift_enabled = true;
        let mut options = remembering(&fx, &memory, config);
        options.embedding_provider = Some(embedding.clone());
        say(&build(options), "rr-topic-test", "Test topic shift").await;
        assert!(embedding.0.get() > 0);
    });
}

/// content deduplication prevents duplicate injection
#[test]
fn content_deduplication_prevents_duplicate_injection() {
    run(|| async {
        let fx = Fixture::new();
        let memory = finding("same content");
        fx.provider
            .once(reads(ONE_ID, "Step"))
            .once(reads(ONE_ID, "Step"))
            .always(says("Done!"));
        say(
            &build(remembering(&fx, &memory, re_retrieval(1.0))),
            "rr-dedup-test",
            "Test dedup",
        )
        .await;
        let last = fx
            .provider
            .chats()
            .last()
            .map(|c| c.system.clone())
            .unwrap_or_default();
        assert!(last.matches("same content").count() <= 1, "{last}");
    });
}

// ── PAOR end to end ───────────────────────────────────────────────────────

/// full PAOR cycle: plan -> tool call -> observe -> reflect -> done
#[test]
fn a_full_paor_cycle_plans_calls_observes_reflects_and_ends() {
    run(|| async {
        let fx = Fixture::new();
        let reading = |id: &str, text: &str, path: &str| {
            uses(
                text,
                vec![call(id, "file_read", &format!(r#"{{"path":"{path}"}}"#))],
            )
        };
        let stage = r#"{"status":"clean","summary":"No issues found."}"#;
        fx.provider
            .once(says(
                "Plan:\n1. Read the file\n2. Analyze content\n\n[GOAL_PLAN] Read and analyze",
            ))
            .once(reading("tc1", "Reading the main file...", "main.cs"))
            .once(reading("tc2", "Reading next file...", "helper.cs"))
            .once(reading("tc3", "One more read...", "utils.cs"))
            .once(says(
                "Analysis complete. The requested files were reviewed.\n\n**DONE**",
            ))
            .once(says(stage))
            .once(says(stage))
            .once(says(stage))
            .once(says(
                r#"{"decision":"approve","summary":"The requested files were analyzed cleanly.","closureStatus":"verified","openInvestigations":[],"findings":[],"requiredActions":[],"reviews":{"security":"not_applicable","code":"clean","simplify":"clean"},"logStatus":"clean"}"#,
            ));
        say(&fx.orch(), "paor-e2e-1", "Analyze the project files").await;

        assert_eq!(fx.provider.chat_count(), 5);
        assert_eq!(fx.read.count(), 3);
        let sent = markdown(&fx, "paor-e2e-1");
        assert!(
            sent.iter().any(|m| m.contains("Analysis complete")),
            "{sent:?}"
        );
    });
}

/// tool failure mid-loop recovery: error -> retry -> success -> done
#[test]
fn a_tool_failure_mid_loop_is_recovered_from() {
    run(|| async {
        let fx = Fixture::new();
        let build_tool = MockTool::new("dotnet_build");
        build_tool.always(succeeds("Build succeeded"));
        fx.read.once(errors("Error: file not found"));
        fx.read.returns("file content here");
        fx.provider
            .once(says("Plan: Build the project"))
            .once(uses(
                "Reading the broken file first.",
                vec![call("tc1", "file_read", r#"{"path":"broken.cs"}"#)],
            ))
            .once(says("CONTINUE - let me try reading a different file"))
            .once(uses(
                "Trying a different file.",
                vec![call("tc2", "file_read", r#"{"path":"fixed.cs"}"#)],
            ))
            .once(uses(
                "Now verifying the recovered state",
                vec![call("tc3", "dotnet_build", "{}")],
            ))
            .once(says("Recovery successful. Task complete.\nDONE"))
            .once(says(
                r#"{"decision":"approve","summary":"Recovery path is complete and verified.","findings":[],"requiredActions":[],"reviews":{"security":"clean","code":"clean","simplify":"clean"},"logStatus":"clean"}"#,
            ));
        let tools: Vec<Rc<dyn ITool>> = vec![fx.read.clone(), fx.write.clone(), build_tool.clone()];
        say(
            &build(fx.options_with(tools)),
            "paor-e2e-recovery",
            "Read the project file",
        )
        .await;

        assert!(fx.provider.chat_count() >= 4);
        assert_eq!(fx.read.count(), 2);
        assert_eq!(build_tool.count(), 1);
    });
}

/// interactive iteration budget is configurable and still stops with a follow-up prompt
#[test]
fn the_interactive_iteration_budget_is_configurable_and_stops_with_a_follow_up() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider.always(uses(
            "Continuing...",
            vec![call("tc-loop", "file_read", r#"{"path":"loop.cs"}"#)],
        ));
        let mut options = fx.options_with(read_only_tools(&fx));
        options.task_config = Some(TaskConfig {
            interactive_max_iterations: 3.0,
            ..DEFAULT_TASK_CONFIG
        });
        say(&build(options), "paor-e2e-maxiter", "Do an infinite task").await;

        assert!(fx.provider.chat_count() <= 3);
        let sent = markdown(&fx, "paor-e2e-maxiter");
        assert!(
            sent.iter().any(|m| m.contains("maximum number of steps")),
            "{sent:?}"
        );
    });
}

/// background iteration budget rolls into a new epoch by default
#[test]
fn the_background_iteration_budget_rolls_into_a_new_epoch() {
    run(|| async {
        let fx = Fixture::new();
        let (metrics, written) = recorder();
        fx.provider
            .once(says("Plan: keep working until complete."))
            .once(uses(
                "Keep going.",
                vec![call(
                    "tc-bg-epoch-1",
                    "file_read",
                    r#"{"path":"loop-1.cs"}"#,
                )],
            ))
            .once(uses(
                "Still working.",
                vec![call(
                    "tc-bg-epoch-2",
                    "file_read",
                    r#"{"path":"loop-2.cs"}"#,
                )],
            ))
            .once(says("Finished after rollover."));
        let mut options = unconfirmed(&fx, read_only_tools(&fx));
        options.metrics_recorder = Some(metrics);
        options.task_config = Some(tasks(2.0, DEFAULT_TASK_CONFIG.background_auto_continue));
        let text = background(
            &build(options),
            "Continue until complete",
            daemon("bg-epoch-rollover"),
        )
        .await;

        assert_eq!(text, "Finished after rollover.");
        assert!(fx.provider.chat_count() >= 4);
        assert_eq!(fx.read.count(), 2);
        // `agentPhase: "complete"`, never `terminatedByIterationBudget: true`: a success.
        assert_eq!(written.only().completion_status, CompletionStatus::Success);
    });
}

/// background iteration budget can stop with an honest checkpoint message when auto-continue is disabled
#[test]
fn a_spent_budget_without_auto_continue_stops_honestly() {
    run(|| async {
        let fx = Fixture::new();
        let (metrics, written) = recorder();
        fx.provider.always(uses(
            "Continuing...",
            vec![call("tc-bg-stop", "file_read", r#"{"path":"loop.cs"}"#)],
        ));
        let mut options = unconfirmed(&fx, read_only_tools(&fx));
        options.metrics_recorder = Some(metrics);
        options.task_config = Some(tasks(2.0, false));
        let text = background(
            &build(options),
            "Infinite background task",
            daemon("bg-budget-stop"),
        )
        .await;

        assert!(text.contains("I got stuck on this task"), "{text}");
        assert!(!text.contains("Task completed"), "{text}");
        assert_eq!(fx.provider.chat_count(), 2);
        assert!(written.only().paor_iterations.is_finite());
    });
}

/// The message after the assistant's truncated one asks it to go on.
fn continued(call: &Call, truncated: &str) {
    let at = call.messages.iter().position(|m| {
        matches!(m, ConversationMessage::Assistant(a)
            if a.content.to_string_lossy().contains(truncated))
    });
    let at = at.expect("the truncated answer");
    assert!(at > 0);
    match &call.messages[at + 1] {
        ConversationMessage::User(user) => match &user.content {
            UserContent::Text(text) => assert!(text.to_string_lossy().contains("cut off")),
            other => panic!("not text: {other:?}"),
        },
        other => panic!("not the user: {other:?}"),
    }
}

/// background task auto-continues on max_tokens truncation instead of terminating
#[test]
fn a_background_task_continues_after_max_tokens() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider
            .once(says("Plan: analyze level generation."))
            .once(truncated(
                "## Analysis Report\n\nHere is the first half of the analysis that got cut off mid-sen",
            ))
            .once(answers(response_using(
                "tence. And here is the complete second half with conclusion.",
                Vec::new(),
                200.0,
                500.0,
            )));
        let mut options = unconfirmed(&fx, read_only_tools(&fx));
        options.task_config = Some(tasks(10.0, DEFAULT_TASK_CONFIG.background_auto_continue));
        let text = background(
            &build(options),
            "Analyze level generation",
            daemon("bg-max-tokens"),
        )
        .await;

        assert_eq!(fx.provider.chat_count(), 3);
        continued(&fx.provider.chat_call(2), "cut off mid-sen");
        assert!(text.contains("conclusion"), "{text}");
    });
}

/// interactive loop auto-continues on max_tokens truncation instead of terminating
#[test]
fn the_interactive_loop_continues_after_max_tokens() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider
            .once(says("Plan: produce the detailed analysis."))
            .once(truncated(
                "Here is part one of my answer that was truncated mid-",
            ))
            .once(answers(response_using(
                "way through. Here is the complete answer.",
                Vec::new(),
                200.0,
                500.0,
            )));
        say(
            &fx.orch(),
            "interactive-max-tokens",
            "Give me a detailed analysis",
        )
        .await;

        assert_eq!(fx.provider.chat_count(), 3);
        continued(&fx.provider.chat_call(2), "truncated mid-");
    });
}

/// P1 reflection override prevents premature DONE when steps have failures
#[test]
fn a_premature_done_after_a_failed_step_is_overridden() {
    run(|| async {
        let fx = Fixture::new();
        let writing = |id: &str, text: &str| {
            uses(
                text,
                vec![call(id, "file_write", r#"{"path":"Assets/Level.cs"}"#)],
            )
        };
        fx.provider
            .once(says("Plan: fix the failing tests."))
            .once(writing("tc-1", "Apply the fix."))
            .once(says("Looks fixed now.\nDONE"))
            .once(writing("tc-2", "Try a different approach."))
            .once(says("Now it works.\nDONE"))
            .always(says("Wrapping up."));
        // `file_write` is not registered: the call fails.
        let mut options = unconfirmed(&fx, read_only_tools(&fx));
        options.task_config = Some(tasks(5.0, false));
        let text = background(
            &build(options),
            "Fix failing tests",
            daemon("bg-p1-override"),
        )
        .await;

        assert!(fx.provider.chat_count() >= 3);
        assert!(!text.contains("Looks fixed now"), "{text}");
    });
}

/// streaming error handling: chatStream throws gracefully handled
#[test]
fn a_throwing_chat_stream_is_handled() {
    run(|| async {
        let fx = Fixture::new();
        let provider = Provider::named("mock-stream");
        provider
            .always(says("Fallback"))
            .always_stream(fails("Stream connection failed"));
        *fx.manager.primary.borrow_mut() = provider.clone();
        *fx.manager.active.borrow_mut() = ("mock-stream".to_owned(), "default".to_owned());
        let channel: Rc<dyn OrchestratorChannel> = Rc::new(Streaming(fx.channel.clone()));
        let mut options = unconfirmed(&fx, read_only_tools(&fx));
        options.channel = channel;
        options.streaming_enabled = Some(true);
        say(&build(options), "paor-e2e-stream-err", "Test streaming").await;

        assert!(provider.chat_count() >= 1);
        assert!(markdown(&fx, "paor-e2e-stream-err").contains(&"Fallback".to_owned()));
    });
}

// ── provider failure circuit breaker ──────────────────────────────────────

/// The options of a circuit breaker case.
fn breaking(fx: &Fixture) -> OrchestratorOptions {
    let mut options = unconfirmed(fx, read_only_tools(fx));
    options.task_config = Some(tasks(20.0, DEFAULT_TASK_CONFIG.background_auto_continue));
    options
}

fn escalates(text: &str) -> bool {
    text.contains("unreliable") || text.contains("switch")
}

/// background loop aborts after sustained provider failures via IterationHealthTracker
#[test]
fn the_background_loop_stops_after_sustained_provider_failures() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider.always(empty());
        let text = background(
            &build(breaking(&fx)),
            "Analyze the codebase",
            daemon("bg-circuit-breaker"),
        )
        .await;
        assert_eq!(fx.provider.chat_count(), 3);
        assert!(
            escalates(&text) || text.contains("not responding"),
            "{text}"
        );
    });
}

/// provider failure counter resets when a real response comes through
#[test]
fn a_real_response_resets_the_provider_failure_counter() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider
            .once(empty())
            .once(empty())
            .once(says("Analysis complete. DONE"))
            .once(empty())
            .once(empty())
            .once(says("Final result. DONE"))
            .always(says("Fallback. DONE"));
        let text = background(
            &build(breaking(&fx)),
            "Analyze the codebase",
            daemon("bg-circuit-reset"),
        )
        .await;
        assert!(!text.contains("Unable to complete this task"), "{text}");
        assert!(fx.provider.chat_count() > 3, "{}", fx.provider.chat_count());
    });
}

/// background loop emits provider_ask_user message at failure threshold
#[test]
fn the_background_loop_asks_about_the_provider_at_the_threshold() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider.always(empty());
        let text = background(
            &build(breaking(&fx)),
            "Analyze the codebase",
            daemon("bg-ask-user"),
        )
        .await;
        assert!(escalates(&text), "{text}");
    });
}

/// injects rich health context into session messages on provider failure
#[test]
fn the_run_goes_on_past_the_first_provider_failure() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider
            .once(empty())
            .once(says("Task complete. **DONE**"))
            .always(says("Fallback. **DONE**"));
        background(
            &build(breaking(&fx)),
            "Simple task",
            daemon("bg-health-context"),
        )
        .await;
        assert!(fx.provider.chat_count() >= 2);
    });
}

// ── supervisor admission ──────────────────────────────────────────────────

#[derive(Default)]
struct Brain(RefCell<Vec<SupervisorContext>>);

#[async_trait::async_trait(?Send)]
impl NodeSupervisor for Brain {
    fn should_execute(&self, _: String, _: Option<GoalTree>) -> Result<bool, AppError> {
        Ok(true)
    }
    async fn execute(
        &self,
        _: String,
        context: SupervisorContext,
    ) -> Result<Option<SupervisorResult>, AppError> {
        self.0.borrow_mut().push(context);
        Ok(Some(SupervisorResult {
            success: true,
            output: js("handled"),
            total_nodes: 1.0,
            succeeded: 1.0,
            failed: 0.0,
            blocked: 0.0,
            skipped: 0.0,
            total_cost: 0.0,
            total_duration: 0.0,
            node_results: Vec::new(),
            partial: false,
            verification: None,
        }))
    }
}

/// hands workspacePolicy "none" to the supervisor context
///
/// The original stubs the classifier to say "complex"; here the real one reads the length of the
/// prompt, so both prompts are long enough to be complex and keep their opening words.
#[test]
fn hands_workspace_policy_none_to_the_supervisor_context() {
    run(|| async {
        let fx = Fixture::new();
        let brain = Rc::new(Brain::default());
        fx.manager.add(fx.provider.clone(), "default");
        let mut options = unconfirmed(&fx, Vec::new());
        options.supervisor_brain = Some(brain.clone());
        options.supervisor_complexity_threshold = Some(ComplexityThreshold::Complex);
        let orch = build(options);
        let request = |prompt: &str, policy| SupervisorAdmissionRequest {
            prompt: js(prompt),
            chat_id: "cli-local".to_owned(),
            channel_type: Some("cli".to_owned()),
            workspace_policy: policy,
            ..SupervisorAdmissionRequest::default()
        };

        let decision = orch
            .clone()
            .evaluate_supervisor_admission(request(
                "The REAL project tree does not compile. Fix the root cause directly on this tree and verify. \
                 It spans the authentication module, the database schema and the end to end checks.",
                Some(WorkspacePolicy::None),
            ))
            .await
            .unwrap();
        assert!(matches!(
            decision,
            SupervisorAdmissionDecision::Supervisor(_)
        ));
        assert_eq!(
            brain.0.borrow()[0].envelope.workspace_policy,
            Some(WorkspacePolicy::None)
        );

        orch.clone()
            .evaluate_supervisor_admission(request(
                "Another long request that is complex enough for the supervisor to take on, which spans \
                 the authentication module, the database schema and the end to end checks.",
                None,
            ))
            .await
            .unwrap();
        assert_eq!(brain.0.borrow()[1].envelope.workspace_policy, None);
    });
}

/// A real retriever over one instinct that matches the background task.
mod instincts {
    use std::rc::Rc;

    use super::ag2_main_support::*;
    use sb_contracts::learning::types::{Instinct, InstinctStats};
    use sb_learning::agents::instinct_retriever::{InstinctRetriever, InstinctRetrieverOptions};
    use sb_learning::learning::matching::pattern_matcher::{PatternMatcher, PatternMatcherOptions};
    use sb_learning::learning::storage::learning_storage::LearningStorage;
    use sb_sqlite::Db;

    pub const ACTION: &str = "Apply the background insight";

    fn instinct(id: &str, trigger: &str, confidence: f64) -> Instinct {
        let now = sb_rt::date_now();
        Instinct {
            id: id.to_owned(),
            name: js(id),
            r#type: "tool_usage".into(),
            status: "active".into(),
            confidence,
            trigger_pattern: js(trigger),
            action: js(ACTION),
            context_conditions: Vec::new(),
            stats: InstinctStats {
                times_suggested: 10.0,
                times_applied: 8.0,
                times_failed: 2.0,
                success_rate: 0.8,
                average_execution_ms: 100.0,
                ..InstinctStats::default()
            },
            created_at: now,
            updated_at: now,
            evolved_to: None,
            source_trajectory_ids: Vec::new(),
            tags: Vec::new(),
            embedding: None,
            bayesian_alpha: None,
            bayesian_beta: None,
            cooling_started_at: None,
            cooling_failures: None,
            origin_session_id: None,
            origin_boot_count: None,
            cross_session_hit_count: None,
            migrated_at: None,
            factor_recency: None,
            factor_consistency: None,
            factor_scope_breadth: None,
            factor_user_validation: None,
            factor_cross_session: None,
            trust_level: None,
            seed: None,
            scope_type: None,
            user_id: None,
        }
    }

    /// The original scripts the retriever's answer; here a real one finds these instincts.
    pub fn retriever(fx: &Fixture, instincts: &[(&str, &str, f64)]) -> Rc<InstinctRetriever> {
        let storage =
            LearningStorage::new(Db::spawn().unwrap(), format!("{}/learning.db", fx.path()));
        storage.initialize().unwrap();
        for (id, trigger, confidence) in instincts {
            storage
                .create_instinct(&instinct(id, trigger, *confidence), None)
                .unwrap();
        }
        Rc::new(InstinctRetriever::new(
            PatternMatcher::new(storage.clone(), PatternMatcherOptions::default()),
            InstinctRetrieverOptions {
                storage: Some(storage),
                ..InstinctRetrieverOptions::default()
            },
        ))
    }
}
