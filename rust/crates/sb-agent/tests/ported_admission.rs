//! The admission cases of `orchestrator.test.ts`. Each test's name is the case's title.
//!
//! The original stubs the classifier to say "complex"; here the real one decides, which reads the
//! length of what it is given (120 characters and more is complex). Where a case's prompt is
//! shorter and nothing grounds it, it is lengthened and keeps its opening words.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::*;
use sb_agent::agents::orchestrator::{
    ComplexityThreshold, Orchestrator, SupervisorAdmissionDecision, SupervisorAdmissionRequest,
};
use sb_contracts::AppError;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::providers::billed_call::ServedUsage;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, TokenUsage, ToolDefinition,
    UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::supervisor::supervisor_types::{WorkerUsageEvent, WorkspacePolicy};
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::goals::types::{
    GoalBlockNode, GoalBlockOutput, GoalTree, build_goal_tree_from_block,
};
use sb_contracts::supervisor::supervisor_types::{SupervisorContext, SupervisorResult};
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_contracts::traits::NodeSupervisor;
use sb_contracts::types::index::ImageSource;
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_js::JsString;
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, PickedProviders,
};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_rt::{Task, start};
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;

/// What the supervisor was asked to do.
#[derive(Default)]
struct Asked {
    should: Vec<(String, bool)>,
    executed: Vec<(String, SupervisorContext)>,
}

struct Brain {
    asked: Rc<RefCell<Asked>>,
    /// When set, `execute` waits for it.
    held: Option<Task<()>>,
}

fn done(output: &str) -> SupervisorResult {
    SupervisorResult {
        success: true,
        output: JsString::from(output),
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
    }
}

#[async_trait::async_trait(?Send)]
impl NodeSupervisor for Brain {
    fn should_execute(&self, task: String, tree: Option<GoalTree>) -> Result<bool, AppError> {
        self.asked.borrow_mut().should.push((task, tree.is_some()));
        Ok(true)
    }
    async fn execute(
        &self,
        task: String,
        context: SupervisorContext,
    ) -> Result<Option<SupervisorResult>, AppError> {
        self.asked
            .borrow_mut()
            .executed
            .push((task.clone(), context));
        if let Some(held) = &self.held {
            held.clone().await;
        }
        Ok(Some(done(&format!("{task} done"))))
    }
}

struct Model {
    vision: bool,
    reply: &'static str,
    seen: Rc<RefCell<Vec<Vec<ConversationMessage>>>>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Model {
    fn name(&self) -> String {
        "mock".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        capabilities(self.vision)
    }
    async fn chat(
        &self,
        _: &JsString,
        messages: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.seen.borrow_mut().push(messages);
        Ok(response(JsString::from(self.reply)))
    }
}

/// A provider and model the manager was asked for.
type ModelAsked = (String, Option<String>);

/// A manager with the preferred model, and, when named, one vision candidate.
struct Manager {
    preferred: Option<Rc<Model>>,
    candidate: Option<Rc<Model>>,
    primary_asked: Rc<RefCell<Vec<ModelAsked>>>,
}

impl PickedProviders for Manager {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some("mock".to_owned()),
            model: Some("default".to_owned()),
            selection_mode: None,
        }))
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        self.list_execution_candidates("")
    }
}

impl EngineProviderManager for Manager {}

impl RoutingProviders for Manager {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        match &self.preferred {
            Some(model) => Ok(model.clone()),
            None => Err(AppError::new("no provider")),
        }
    }
    fn get_provider_by_name(
        &self,
        _: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        let found = if model == Some("vision-model") {
            self.candidate.clone()
        } else {
            None
        };
        Ok(found.map(|m| m as Rc<dyn IAIProvider>))
    }
    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        self.primary_asked
            .borrow_mut()
            .push((name.to_owned(), model.map(str::to_owned)));
        self.get_provider_by_name(name, model)
    }
    fn get_provider_capabilities(
        &self,
        _: &str,
        model: Option<&str>,
    ) -> Result<Option<ProviderCapabilities>, AppError> {
        Ok(Some(capabilities(model == Some("vision-model"))))
    }
    fn list_execution_candidates(&self, _: &str) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(vec![AvailableProvider {
            name: if self.candidate.is_some() {
                "candidate"
            } else {
                "mock"
            }
            .to_owned(),
            default_model: Some(
                if self.candidate.is_some() {
                    "vision-model"
                } else {
                    "default"
                }
                .to_owned(),
            ),
        }])
    }
}

struct World {
    o: Rc<Orchestrator>,
    asked: Rc<RefCell<Asked>>,
}

fn world(providers: Rc<dyn EngineProviderManager>, held: Option<Task<()>>) -> World {
    let asked = Rc::new(RefCell::new(Asked::default()));
    let mut opts = options(providers, Vec::new(), Rc::default(), "/tmp/test-project");
    opts.supervisor_brain = Some(Rc::new(Brain {
        asked: asked.clone(),
        held,
    }));
    opts.supervisor_complexity_threshold = Some(ComplexityThreshold::Complex);
    // The grounding call is billed by the second half's engine; these cases do not look at it.
    opts.test_hooks.record_provider_usage = Some(Rc::new(|_, _, _, _| ()));
    World {
        o: Orchestrator::new(opts).unwrap(),
        asked,
    }
}

fn run(body: impl std::future::Future<Output = ()> + 'static) {
    let dir = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/admission.log", dir.path())).unwrap();
    sb_rt::run(body).unwrap();
}

fn request(prompt: &str, chat_id: &str) -> SupervisorAdmissionRequest {
    SupervisorAdmissionRequest {
        prompt: JsString::from(prompt),
        chat_id: chat_id.to_owned(),
        channel_type: Some("web".to_owned()),
        ..SupervisorAdmissionRequest::default()
    }
}

const PADDING: &str = ", which spans the authentication module, the database schema, the integration tests and the end to end checks";

const SCREENSHOT: &str = "Inspect this screenshot, which shows the settings panel of the editor tool with clipped labels, a misaligned footer and overlap";

fn output_of(decision: SupervisorAdmissionDecision) -> String {
    match decision {
        SupervisorAdmissionDecision::Supervisor(result) => result.output.to_string_lossy(),
        other => panic!("not the supervisor: {}", other.reason().as_str()),
    }
}

/// Two admissions of one chat that differ only in what `apart` changes run side by side.
fn side_by_side(
    title: &'static str,
    apart: fn(&mut SupervisorAdmissionRequest, &'static str),
    values: [&'static str; 2],
) {
    run(async move {
        let gate: Task<()> = Task::pending();
        let provider = Scripted::silent();
        let w = world(Rc::new(Providers(provider.clone())), Some(gate.clone()));
        let prompts = [format!("{title} A{PADDING}"), format!("{title} B{PADDING}")];
        let admit = |index: usize| {
            let mut req = request(&prompts[index], "shared-chat");
            apart(&mut req, values[index]);
            start(w.o.clone().evaluate_supervisor_admission(req))
        };
        let (first, second) = (admit(0), admit(1));
        for _ in 0..10_000 {
            if w.asked.borrow().executed.len() == 2 {
                break;
            }
            sb_rt::yield_now().await;
        }
        assert_eq!(w.asked.borrow().executed.len(), 2);
        gate.settle(());
        assert_eq!(
            output_of(first.await.unwrap()),
            format!("{} done", prompts[0])
        );
        assert_eq!(
            output_of(second.await.unwrap()),
            format!("{} done", prompts[1])
        );
        assert!(provider.asked.borrow().is_empty());
    });
}

#[test]
fn lets_concurrent_complex_background_tasks_use_supervisor_on_different_conversations() {
    side_by_side(
        "Cross-conversation task",
        |req, value| req.conversation_id = Some(value.to_owned()),
        ["thread-1", "thread-2"],
    );
}

#[test]
fn lets_concurrent_complex_background_tasks_use_supervisor_on_different_channels_with_the_same_conversation()
 {
    side_by_side(
        "Cross-channel task",
        |req, value| {
            req.channel_type = Some(value.to_owned());
            req.conversation_id = Some("thread-42".to_owned());
        },
        ["web", "telegram"],
    );
}

fn png_attachment(name: &str, kind: &str, mime: &str, data: &[u8]) -> Attachment {
    Attachment {
        r#type: AttachmentType::parse(kind).unwrap(),
        name: name.to_owned().into(),
        url: None,
        data: Some(data.to_vec()),
        mime_type: Some(mime.to_owned()),
        size: Some(8.0),
    }
}

fn typed_and_image(text: &str) -> UserContent {
    use sb_contracts::agents::providers::provider_core_interface::MessageContent;
    UserContent::Blocks(vec![
        MessageContent::Text {
            text: JsString::from(text),
        },
        MessageContent::Image {
            source: ImageSource::Base64 {
                media_type: "image/png".to_owned(),
                data: "cG5n".to_owned(),
            },
        },
    ])
}

fn model(vision: bool, reply: &'static str) -> Rc<Model> {
    Rc::new(Model {
        vision,
        reply,
        seen: Rc::default(),
    })
}

fn managed(preferred: Option<Rc<Model>>, candidate: Option<Rc<Model>>) -> Rc<Manager> {
    Rc::new(Manager {
        preferred,
        candidate,
        primary_asked: Rc::default(),
    })
}

fn planning_prompt(asked: &Asked) -> String {
    asked.executed[0]
        .1
        .planning_prompt
        .as_ref()
        .unwrap()
        .to_string_lossy()
}

#[test]
fn builds_a_supervisor_planning_prompt_for_rich_input_without_leaking_it_into_the_visible_task() {
    run(async {
        let grounding = model(
            true,
            "- The screenshot contains a broken layout and clipped panel labels.",
        );
        let w = world(managed(Some(grounding.clone()), None), None);
        let prompt =
            format!("Inspect this screenshot and explain the layout bug in detail{PADDING}");
        let prompt = prompt.as_str();
        let decision =
            w.o.clone()
                .evaluate_supervisor_admission(SupervisorAdmissionRequest {
                    user_content: Some(typed_and_image(prompt)),
                    attachments: Some(vec![
                        png_attachment("layout.png", "image", "image/png", b"png-data"),
                        png_attachment("trace.txt", "document", "text/plain", b"trace-data"),
                    ]),
                    ..request(prompt, "chat-vision-decision")
                })
                .await
                .unwrap();
        assert!(matches!(
            decision,
            SupervisorAdmissionDecision::Supervisor(_)
        ));
        let asked = w.asked.borrow();
        assert!(asked.should[0].0.contains("Grounded multimodal context:"));
        assert!(!asked.should[0].1);
        let (task, context) = &asked.executed[0];
        assert_eq!(task, prompt);
        assert!(matches!(
            context.envelope.user_content,
            Some(UserContent::Blocks(_))
        ));
        assert!(context.envelope.attachments.is_some());
        assert!(planning_prompt(&asked).contains("Document attachment: trace.txt (text/plain)"));
        assert!(planning_prompt(&asked).contains("Grounded multimodal context:"));
        let seen = grounding.seen.borrow();
        let ConversationMessage::User(user) = &seen[0][0] else {
            panic!("the grounding call asks as the user");
        };
        let UserContent::Blocks(blocks) = &user.content else {
            panic!("blocks");
        };
        assert!(blocks.iter().any(|block| matches!(
            block,
            sb_contracts::agents::providers::provider_core_interface::MessageContent::Text { text }
                if text.to_string_lossy().contains("Document attachment: trace.txt (text/plain)")
        )));
    });
}

#[test]
fn re_decomposes_rich_input_goal_trees_instead_of_reusing_the_prebuilt_tree() {
    run(async {
        let w = world(
            managed(
                Some(model(true, "- Screenshot shows a broken HUD alignment.")),
                None,
            ),
            None,
        );
        let block = GoalBlockOutput {
            is_goal: true,
            estimated_minutes: 4.0,
            nodes: vec![GoalBlockNode {
                id: JsString::from("s1"),
                task: JsString::from("Inspect screenshot notes"),
                depends_on: Vec::new(),
            }],
        };
        let tree = build_goal_tree_from_block(
            &block,
            "thread-rich-tree",
            &JsString::from(SCREENSHOT),
            Some(&JsString::from("text-only plan")),
        )
        .unwrap();
        let decision =
            w.o.clone()
                .evaluate_supervisor_admission(SupervisorAdmissionRequest {
                    goal_tree: Some(tree),
                    user_content: Some(typed_and_image(SCREENSHOT)),
                    attachments: Some(vec![png_attachment(
                        "layout.png",
                        "image",
                        "image/png",
                        b"png-data",
                    )]),
                    ..request(SCREENSHOT, "chat-rich-tree")
                })
                .await
                .unwrap();
        assert!(matches!(
            decision,
            SupervisorAdmissionDecision::Supervisor(_)
        ));
        let asked = w.asked.borrow();
        assert!(asked.should[0].0.contains("Grounded multimodal context:"));
        assert!(!asked.should[0].1);
        assert!(asked.executed[0].1.goal_tree.is_none());
        assert!(planning_prompt(&asked).contains("Grounded multimodal context:"));
    });
}

#[test]
fn uses_the_candidate_default_model_when_selecting_a_vision_planning_provider() {
    run(async {
        let candidate = model(true, "- Grounded screenshot details from the vision model.");
        let manager = managed(Some(model(false, "")), Some(candidate));
        let w = world(manager.clone(), None);
        let decision =
            w.o.clone()
                .evaluate_supervisor_admission(SupervisorAdmissionRequest {
                    attachments: Some(vec![png_attachment(
                        "layout.png",
                        "image",
                        "image/png",
                        b"png-data",
                    )]),
                    ..request(SCREENSHOT, "chat-vision-candidate")
                })
                .await
                .unwrap();
        assert!(matches!(
            decision,
            SupervisorAdmissionDecision::Supervisor(_)
        ));
        let asked = manager.primary_asked.borrow();
        assert!(asked.contains(&("mock".to_owned(), Some("default".to_owned()))));
        assert!(asked.contains(&("candidate".to_owned(), Some("vision-model".to_owned()))));
        assert_eq!(w.asked.borrow().executed.len(), 1);
    });
}

#[test]
fn falls_back_to_the_direct_worker_path_when_rich_input_cannot_be_grounded_for_supervisor_planning()
{
    run(async {
        let w = world(managed(Some(model(false, "")), None), None);
        let prompt =
            format!("Inspect this screenshot and explain the layout bug in detail{PADDING}");
        let prompt = prompt.as_str();
        let decision =
            w.o.clone()
                .evaluate_supervisor_admission(SupervisorAdmissionRequest {
                    user_content: Some(typed_and_image(prompt)),
                    attachments: Some(vec![png_attachment(
                        "layout.png",
                        "image",
                        "image/png",
                        b"png-data",
                    )]),
                    ..request(prompt, "chat-vision-fallback")
                })
                .await
                .unwrap();
        assert!(matches!(
            decision,
            SupervisorAdmissionDecision::DirectWorker(_)
        ));
        assert_eq!(decision.reason().as_str(), "multimodal_passthrough");
        assert!(w.asked.borrow().executed.is_empty());
    });
}

/// The original's `{ id, workspaceId, release }`.
struct Lease;

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "lease-1".to_owned()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        "/tmp/lease-1".to_owned()
    }
    fn lease_root(&self) -> String {
        "/tmp/lease-1".to_owned()
    }
    fn path(&self) -> String {
        "/tmp/lease-1".to_owned()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        0.0
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        Err(AppError::new("the original's lease has no commit"))
    }
    async fn release(&self) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn forwards_the_shared_worker_envelope_into_supervisor_execution() {
    run(async {
        let w = world(Rc::new(Providers(Scripted::silent())), None);
        let prompt = format!("Investigate the complex failure{PADDING}");
        let lease: Rc<dyn WorkspaceLease> = Rc::new(Lease);
        let recorded = Rc::new(RefCell::new(Vec::new()));
        let recorder = recorded.clone();
        let decision =
            w.o.clone()
                .evaluate_supervisor_admission(SupervisorAdmissionRequest {
                    conversation_id: Some("thread-9".to_owned()),
                    user_id: Some("user-1".to_owned()),
                    task_run_id: Some("taskrun_123".to_owned()),
                    user_content: Some(UserContent::Text(JsString::from(prompt.as_str()))),
                    on_usage: Some(Rc::new(move |usage: TaskUsageEvent| {
                        recorder.borrow_mut().push((
                            usage.provider,
                            usage.input_tokens,
                            usage.output_tokens,
                        ));
                        Ok(())
                    })),
                    workspace_lease: Some(lease.clone()),
                    ..request(&prompt, "chat-supervisor-envelope")
                })
                .await
                .unwrap();
        assert!(matches!(
            decision,
            SupervisorAdmissionDecision::Supervisor(_)
        ));
        let asked = w.asked.borrow();
        let (task, context) = &asked.executed[0];
        let envelope = &context.envelope;
        assert_eq!(task, &prompt);
        assert_eq!(envelope.chat_id, "chat-supervisor-envelope");
        assert_eq!(envelope.channel_type.as_deref(), Some("web"));
        assert_eq!(envelope.conversation_id.as_deref(), Some("thread-9"));
        assert_eq!(envelope.user_id.as_deref(), Some("user-1"));
        assert_eq!(envelope.task_run_id.as_deref(), Some("taskrun_123"));
        assert!(matches!(
            &envelope.user_content,
            Some(UserContent::Text(text)) if text.to_string_lossy() == prompt
        ));
        let forwarded = envelope.workspace_lease.as_ref().unwrap();
        assert!(std::ptr::addr_eq(Rc::as_ptr(forwarded), Rc::as_ptr(&lease)));
        // The envelope's recorder wraps the caller's: what it is told arrives there.
        (envelope.on_usage.as_ref().unwrap())(WorkerUsageEvent {
            provider: "worker".to_owned(),
            model: None,
            input_tokens: 7.0,
            output_tokens: 9.0,
            cache_creation_input_tokens: None,
            cache_read_input_tokens: None,
        })
        .unwrap();
        assert_eq!(*recorded.borrow(), [("worker".to_owned(), 7.0, 9.0)]);
    });
}

#[test]
fn hands_workspace_policy_none_to_the_supervisor_context() {
    run(async {
        let w = world(Rc::new(Providers(Scripted::silent())), None);
        let first = format!(
            "The REAL project tree does not compile. Fix the root cause directly on this tree and verify{PADDING}."
        );
        let second = format!(
            "Another long request that is complex enough for the supervisor to take on{PADDING}."
        );
        for (prompt, policy) in [(first, Some(WorkspacePolicy::None)), (second, None)] {
            let decision =
                w.o.clone()
                    .evaluate_supervisor_admission(SupervisorAdmissionRequest {
                        workspace_policy: policy,
                        ..request(&prompt, "cli-local")
                    })
                    .await
                    .unwrap();
            assert!(matches!(
                decision,
                SupervisorAdmissionDecision::Supervisor(_)
            ));
        }
        let asked = w.asked.borrow();
        assert_eq!(
            asked.executed[0].1.envelope.workspace_policy,
            Some(WorkspacePolicy::None)
        );
        assert_eq!(asked.executed[1].1.envelope.workspace_policy, None);
    });
}

/// Plans with one call of its own, as the brain's decomposer does, and reports what it spent.
struct PlanningBrain;

#[async_trait::async_trait(?Send)]
impl NodeSupervisor for PlanningBrain {
    fn should_execute(&self, _: String, _: Option<GoalTree>) -> Result<bool, AppError> {
        Ok(true)
    }
    async fn execute(
        &self,
        _: String,
        context: SupervisorContext,
    ) -> Result<Option<SupervisorResult>, AppError> {
        (context.on_planning_usage.unwrap())(ServedUsage {
            provider: "planner".to_owned(),
            model: None,
            usage: TokenUsage {
                input_tokens: 1800.0,
                output_tokens: 600.0,
                total_tokens: 2400.0,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
                cache_read_field: None,
            },
        })
        .unwrap();
        Ok(Some(done("imported")))
    }
}

/// The shell's half of `supervisor-planning-usage.test.ts`; the brain stands in.
#[test]
fn bills_the_plan_calls_tokens_once_to_the_tasks_usage_record_the_rate_limiter_and_the_metrics() {
    run(async {
        let metrics = Rc::new(MetricsCollector::new());
        let limiter = Rc::new(RateLimiter::new(RateLimitOptions::default(), None).unwrap());
        let mut opts = options(
            Rc::new(Providers(Scripted::silent())),
            Vec::new(),
            Rc::default(),
            "/tmp/test-project",
        );
        opts.supervisor_brain = Some(Rc::new(PlanningBrain));
        opts.metrics = Some(metrics.clone());
        opts.rate_limiter = Some(limiter.clone());
        let o = Orchestrator::new(opts).unwrap();
        let billed = Rc::new(RefCell::new(Vec::new()));
        let seen = billed.clone();
        let mut req = request(
            &format!("Import recipes from three file formats{PADDING}"),
            "chat-1",
        );
        req.on_usage = Some(Rc::new(move |usage: TaskUsageEvent| {
            seen.borrow_mut()
                .push((usage.provider, usage.input_tokens, usage.output_tokens));
            Ok(())
        }));

        let decision = o.evaluate_supervisor_admission(req).await.unwrap();

        assert_eq!(output_of(decision), "imported");
        assert_eq!(*billed.borrow(), [("planner".to_owned(), 1800.0, 600.0)]);
        let totals = metrics.get_snapshot(None).total_tokens;
        assert_eq!((totals.input, totals.output), (1800.0, 600.0));
        assert_eq!(limiter.get_snapshot().tokens_today, 2400.0);
    });
}
