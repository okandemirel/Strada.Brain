//! Cases of the original's orchestrator tests whose subject is in this half of the class. Each
//! test's name is the case's title.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::vault::register;
use common::*;
use sb_agent::agents::orchestrator::EngineShell;
use sb_agent::agents::orchestrator::{
    ComplexityThreshold, Orchestrator, SupervisorAdmissionDecision, SupervisorAdmissionRequest,
    TaskExecutionContext, WorkerToolMetadata, build_user_content, is_install_consent,
};
use sb_config::config::strada_deps::{
    StradaDepInstallSource, StradaDepsStatus, StradaFrameworkCheckout,
};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{MessageContent, UserContent};
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::goals::types::GoalTree;
use sb_contracts::supervisor::supervisor_types::{SupervisorContext, SupervisorResult};
use sb_contracts::traits::NodeSupervisor;
use sb_contracts::types::index::ImageSource;
use sb_engine::agent_core::engine::setup::SetupDeps;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::TempDir;
use sb_retrieval::vault::vault_registry::VaultRegistry;

fn run(body: impl std::future::Future<Output = ()> + 'static) {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/surfaces.log", logs.path())).unwrap();
    sb_rt::run(body).unwrap();
}

// ── orchestrator-media.test.ts ──────────────────────────────────────────────────────────────

fn attachment(
    kind: &str,
    name: &str,
    mime: &str,
    data: Option<&[u8]>,
    url: Option<&str>,
) -> Attachment {
    Attachment {
        r#type: AttachmentType::parse(kind).unwrap(),
        name: name.to_owned(),
        url: url.map(str::to_owned),
        data: data.map(<[u8]>::to_vec),
        mime_type: Some(mime.to_owned()),
        size: Some(1.0),
    }
}

fn content(text: &str, attachments: Option<&[Attachment]>, vision: bool) -> UserContent {
    build_user_content(&JsString::from(text), attachments, vision)
}

fn plain_text(content: UserContent) -> String {
    match content {
        UserContent::Text(text) => text.to_string_lossy(),
        UserContent::Blocks(_) => panic!("blocks"),
    }
}

fn blocks(content: UserContent) -> Vec<MessageContent> {
    match content {
        UserContent::Blocks(blocks) => blocks,
        UserContent::Text(_) => panic!("text"),
    }
}

fn block_text(block: &MessageContent) -> String {
    match block {
        MessageContent::Text { text } => text.to_string_lossy(),
        _ => panic!("not text"),
    }
}

#[test]
fn returns_plain_string_when_no_attachments() {
    assert_eq!(plain_text(content("hello", None, true)), "hello");
}

#[test]
fn returns_plain_string_when_attachments_is_empty() {
    assert_eq!(plain_text(content("hello", Some(&[]), true)), "hello");
}

#[test]
fn returns_text_with_notes_when_vision_not_supported() {
    let files = [attachment(
        "image",
        "photo.jpg",
        "image/jpeg",
        Some(b"x"),
        None,
    )];
    let out = plain_text(content("hello", Some(&files), false));
    assert!(out.contains("hello"));
    assert!(out.contains("[Attached: photo.jpg (image/jpeg)]"));
}

#[test]
fn returns_message_content_with_image_blocks_when_vision_supported() {
    let files = [attachment(
        "image",
        "photo.jpg",
        "image/jpeg",
        Some(b"fake-image"),
        None,
    )];
    let out = blocks(content("describe this", Some(&files), true));
    assert_eq!(out.len(), 2);
    assert_eq!(block_text(&out[0]), "describe this");
    let MessageContent::Image {
        source: ImageSource::Base64 { media_type, data },
    } = &out[1]
    else {
        panic!("not a base64 image");
    };
    assert_eq!(media_type, "image/jpeg");
    assert_eq!(data, "ZmFrZS1pbWFnZQ==");
}

#[test]
fn uses_url_source_when_data_is_missing_but_url_is_present() {
    let files = [attachment(
        "image",
        "photo.jpg",
        "image/jpeg",
        None,
        Some("https://example.com/img.jpg"),
    )];
    let out = blocks(content("look", Some(&files), true));
    let MessageContent::Image {
        source: ImageSource::Url { url },
    } = &out[1]
    else {
        panic!("not a url image");
    };
    assert_eq!(url, "https://example.com/img.jpg");
}

#[test]
fn skips_non_image_attachments_in_vision_mode_adds_text_note() {
    let files = [
        attachment("document", "readme.pdf", "application/pdf", None, None),
        attachment("image", "photo.png", "image/png", Some(b"x"), None),
    ];
    let out = blocks(content("check these", Some(&files), true));
    assert_eq!(out.len(), 2);
    assert!(block_text(&out[0]).contains("check these"));
    assert!(block_text(&out[0]).contains("[Attached: readme.pdf"));
    assert!(matches!(out[1], MessageContent::Image { .. }));
}

#[test]
fn handles_image_with_no_text() {
    let files = [attachment(
        "image",
        "photo.jpg",
        "image/jpeg",
        Some(b"img"),
        None,
    )];
    let out = blocks(content("", Some(&files), true));
    assert_eq!(out.len(), 2);
    assert_eq!(block_text(&out[0]), "What is in this image?");
    assert!(matches!(out[1], MessageContent::Image { .. }));
}

#[test]
fn returns_text_with_notes_for_non_vision_attachments_only() {
    let files = [attachment(
        "document",
        "readme.pdf",
        "application/pdf",
        None,
        None,
    )];
    let out = plain_text(content("read", Some(&files), true));
    assert!(out.contains("read"));
    assert!(out.contains("[Attached: readme.pdf (application/pdf)]"));
}

// ── orchestrator-deps-setup.test.ts ─────────────────────────────────────────────────────────

#[test]
fn accepts_a_reply_that_starts_with_the_answer_word() {
    for reply in ["yes", "Yes!", "evet", "Evet, kur", "kur", "  yes please"] {
        assert!(
            is_install_consent(&JsString::from(reply)).unwrap(),
            "{reply}"
        );
    }
}

#[test]
fn does_not_read_a_word_that_merely_contains_it_as_consent() {
    for reply in [
        "I did this yesterday",
        "yesterday",
        "eyes",
        "okur",
        "kurşun",
        "kurmayın",
        "hayır",
        "no",
    ] {
        assert!(
            !is_install_consent(&JsString::from(reply)).unwrap(),
            "{reply}"
        );
    }
}

#[test]
fn points_at_the_framework_vaults_for_sources_outside_the_project_never_at_their_folders() {
    run(async {
        let project = "/tmp/deps-setup-test";
        let core = format!("{project}/Packages/Submodules/Strada.Core");
        let registry = VaultRegistry::new();
        for (id, root, name) in [
            ("generic:aaaa1111", "/work/Strada.MCP", "Strada.MCP"),
            ("generic:bbbb2222", "/work/Strada.Modules", "Strada.Modules"),
        ] {
            register(
                &registry,
                &obj(vec![("id", s(id)), ("root", s(root)), ("name", s(name))]),
            );
        }
        let mut opts = options(
            Rc::new(Providers(Scripted::silent())),
            Vec::new(),
            Rc::default(),
            project,
        );
        opts.vault_registry = Some(registry);
        opts.strada_deps = Some(StradaDepsStatus {
            core_installed: true,
            core_path: Some(JsString::from(core.as_str())),
            modules_checkout: Some(StradaFrameworkCheckout {
                path: "/work/Strada.Modules".to_owned(),
                source: StradaDepInstallSource::SiblingCheckout,
                version: s("1.0.0"),
                commit: Some("abc1234".to_owned()),
            }),
            mcp_installed: true,
            mcp_path: Some("/work/Strada.MCP".to_owned()),
            mcp_version: s("1.0.0"),
            mcp_source: Some(StradaDepInstallSource::SiblingCheckout),
            ..StradaDepsStatus::default()
        });
        let prompt = Orchestrator::new(opts)
            .unwrap()
            .system_prompt()
            .unwrap()
            .to_string_lossy();
        assert!(!prompt.contains("/work/Strada.MCP/src/tools"));
        assert!(!prompt.contains("may be read for reference"));
        assert!(prompt.contains("`vault_search` with vaultId \"Strada.MCP\""));
        assert!(prompt.contains("`vault_search` with vaultId \"Strada.Modules\""));
        // The vendored Core is inside the project: its folder is still named.
        assert!(prompt.contains(&format!("Strada.Core authoritative source root: {core}")));
        assert!(!prompt.contains("Packages/Submodules/Strada.Core is outside this project"));
    });
}

// ── orchestrator-tool-offer.test.ts ─────────────────────────────────────────────────────────

/// The names offered to the model for a project folder holding `files`.
fn offered(files: &[&str]) -> Vec<String> {
    let project = TempDir::new().unwrap();
    for file in files {
        std::fs::write(format!("{}/{file}", project.path()), "").unwrap();
    }
    let schema = obj(vec![
        ("type", s("object")),
        ("properties", Value::Object(Object::new())),
    ]);
    let tools = [
        "dotnet_build",
        "dotnet_test",
        "unity_verify_change",
        "file_read",
    ]
    .iter()
    .map(|name| {
        Tool::of(&obj(vec![
            ("name", s(name)),
            ("description", s(name)),
            ("inputSchema", schema.clone()),
        ]))
    })
    .collect();
    let mut opts = options(
        Rc::new(Providers(Scripted::silent())),
        tools,
        Rc::default(),
        &project.path(),
    );
    opts.test_hooks.register_tool = Some(Rc::new(|o: &Orchestrator, tool, _| {
        o.put_tool_for_tests(
            tool,
            metadata_of(&obj(vec![("readOnly", Value::from(true))])),
        );
        Ok(())
    }));
    Orchestrator::new(opts)
        .unwrap()
        .build_worker_tool_definitions()
        .unwrap()
        .into_iter()
        .map(|d| d.name)
        .collect()
}

fn has(names: &[String], name: &str) -> bool {
    names.iter().any(|n| n == name)
}

#[test]
fn leaves_out_dotnet_tools_when_the_project_has_no_solution() {
    run(async {
        let names = offered(&[]);
        assert!(!has(&names, "dotnet_build"));
        assert!(!has(&names, "dotnet_test"));
    });
}

#[test]
fn still_offers_the_tool_that_works_without_an_editor() {
    run(async {
        let names = offered(&[]);
        assert!(has(&names, "unity_verify_change"));
        assert!(has(&names, "file_read"));
    });
}

#[test]
fn offers_them_once_a_solution_exists() {
    run(async {
        let names = offered(&["Game.sln"]);
        assert!(has(&names, "dotnet_build"));
        assert!(has(&names, "dotnet_test"));
    });
}

#[test]
fn offers_them_for_a_csproj_as_well_as_a_sln() {
    run(async {
        let names = offered(&["Game.csproj"]);
        assert!(has(&names, "dotnet_build"));
    });
}

// ── orchestrator-admission.test.ts ──────────────────────────────────────────────────────────

/// Present but never reached in these cases: admission returns before it, or its answer is not
/// what the case looks at.
struct Brain;

#[async_trait::async_trait(?Send)]
impl NodeSupervisor for Brain {
    fn should_execute(&self, _: String, _: Option<GoalTree>) -> Result<bool, AppError> {
        Ok(true)
    }
    async fn execute(
        &self,
        _: String,
        _: SupervisorContext,
    ) -> Result<Option<SupervisorResult>, AppError> {
        Ok(None)
    }
}

/// Longer than the 60-character pre-filter, so length alone would admit it.
const LONG_MODERATE_PROMPT: &str = "Add one C# file, Assets/Scripts/Tides/TideTable.cs, with a small class that returns the next high tide for a given day.";

/// Why a request is not sent to the supervisor; `None` when it is.
async fn refusal(prompt: &'static str, threshold: ComplexityThreshold) -> Option<String> {
    let mut opts = options(
        Rc::new(Providers(Scripted::silent())),
        Vec::new(),
        Rc::default(),
        "/project",
    );
    opts.supervisor_brain = Some(Rc::new(Brain));
    opts.supervisor_complexity_threshold = Some(threshold);
    let decision = Orchestrator::new(opts)
        .unwrap()
        .evaluate_supervisor_admission(SupervisorAdmissionRequest {
            prompt: JsString::from(prompt),
            chat_id: "admission".to_owned(),
            channel_type: Some("cli".to_owned()),
            ..SupervisorAdmissionRequest::default()
        })
        .await
        .unwrap();
    match decision {
        SupervisorAdmissionDecision::Supervisor(_) => None,
        other => Some(other.reason().as_str().to_owned()),
    }
}

#[test]
fn sends_a_long_but_only_moderate_request_to_the_direct_worker() {
    run(async {
        let reason = refusal(LONG_MODERATE_PROMPT, ComplexityThreshold::Complex).await;
        assert_eq!(reason.as_deref(), Some("low_complexity"));
    });
}

#[test]
fn still_admits_a_genuinely_complex_request() {
    run(async {
        let reason = refusal(
            // The real classifier calls 120 characters and more complex.
            "Design and implement a multiplayer inventory system with persistence, networking, a lobby and a UI, then profile all of it",
            ComplexityThreshold::Complex,
        )
        .await;
        assert_ne!(reason.as_deref(), Some("low_complexity"));
    });
}

#[test]
fn honours_a_lowered_threshold() {
    run(async {
        let reason = refusal(LONG_MODERATE_PROMPT, ComplexityThreshold::Moderate).await;
        assert_ne!(reason.as_deref(), Some("low_complexity"));
    });
}

// ── tool-circuit-breaker.test.ts ────────────────────────────────────────────────────────────

const COOLDOWN: f64 = 60_000.0;

/// An orchestrator with no tools, for the cases that only look at its counters.
fn bare() -> Rc<Orchestrator> {
    let mut opts = options(
        Rc::new(Providers(Scripted::silent())),
        Vec::new(),
        Rc::default(),
        "/project",
    );
    with_write_host(&mut opts);
    Orchestrator::new(opts).unwrap()
}

fn failed(b: &Orchestrator, scope: &str, tool: &str, target: &str) {
    b.track_tool_error(scope, tool, true, Some(&JsString::from(target)));
}

/// `[count, measured, retryAfterMs]` when the call is refused.
fn refused(
    b: &Orchestrator,
    scope: &str,
    tool: &str,
    target: &str,
    now: f64,
) -> Option<(f64, &'static str, f64)> {
    b.tool_is_circuit_broken(scope, tool, Some(&JsString::from(target)), Some(now))
        .map(|v| (v.count, v.measured.as_str(), v.retry_after_ms))
}

#[test]
fn keeps_the_tool_when_each_failure_is_a_different_target() {
    run(async {
        let b = bare();
        for name in [
            "Titration",
            "Distillation",
            "Centrifuge",
            "Spectrometer",
            "Burette",
            "Pipette",
            "Desiccator",
            "Autoclave",
            "Fumehood",
        ] {
            failed(&b, "c", "file_read", &format!("lab/{name}/missing.ts"));
        }
        assert_eq!(
            refused(&b, "c", "file_read", "lab/Reagents/missing.ts", 0.0),
            None
        );
    });
}

#[test]
fn stops_the_same_call_repeating() {
    run(async {
        let b = bare();
        for _ in 0..3 {
            failed(&b, "c", "file_read", "same.cs");
        }
        let verdict = refused(&b, "c", "file_read", "same.cs", 0.0).unwrap();
        assert_eq!((verdict.0, verdict.1), (3.0, "same target"));
    });
}

#[test]
fn still_disables_a_tool_that_fails_on_everything() {
    run(async {
        let b = bare();
        for i in 0..12 {
            failed(&b, "c", "file_read", &format!("f{i}.cs"));
        }
        let verdict = refused(&b, "c", "file_read", "f99.cs", 0.0).unwrap();
        assert_eq!((verdict.0, verdict.1), (12.0, "across targets"));
    });
}

#[test]
fn a_success_clears_both_counts() {
    run(async {
        let b = bare();
        for _ in 0..3 {
            failed(&b, "c", "file_read", "same.cs");
        }
        b.track_tool_error("c", "file_read", false, Some(&JsString::from("same.cs")));
        assert_eq!(refused(&b, "c", "file_read", "same.cs", 0.0), None);
    });
}

#[test]
fn keeps_chats_apart() {
    run(async {
        let b = bare();
        for _ in 0..3 {
            failed(&b, "a", "file_read", "same.cs");
        }
        assert_eq!(refused(&b, "b", "file_read", "same.cs", 0.0), None);
    });
}

#[test]
fn stays_tripped_inside_the_cooldown() {
    run(async {
        let b = bare();
        for _ in 0..3 {
            failed(&b, "c", "file_write", "same.cs");
        }
        let first = refused(&b, "c", "file_write", "same.cs", 1_000.0).unwrap();
        assert_eq!((first.0, first.2), (3.0, COOLDOWN));
        let later = refused(&b, "c", "file_write", "same.cs", 1_000.0 + COOLDOWN / 2.0).unwrap();
        assert_eq!((later.0, later.2), (3.0, COOLDOWN / 2.0));
    });
}

#[test]
fn admits_one_probe_after_the_cooldown_a_failing_probe_re_trips_a_passing_one_clears() {
    run(async {
        let b = bare();
        for _ in 0..3 {
            failed(&b, "c", "file_write", "same.cs");
        }
        refused(&b, "c", "file_write", "same.cs", 1_000.0);
        assert_eq!(
            refused(&b, "c", "file_write", "same.cs", 1_000.0 + COOLDOWN),
            None
        );
        failed(&b, "c", "file_write", "same.cs");
        let again = refused(&b, "c", "file_write", "same.cs", 2_000.0 + COOLDOWN).unwrap();
        assert_eq!((again.0, again.2), (3.0, COOLDOWN));
        refused(&b, "c", "file_write", "same.cs", 2_000.0 + 2.0 * COOLDOWN);
        b.track_tool_error("c", "file_write", false, Some(&JsString::from("same.cs")));
        assert_eq!(
            refused(&b, "c", "file_write", "same.cs", 2_000.0 + 2.0 * COOLDOWN),
            None
        );
    });
}

#[test]
fn reopens_the_tool_wide_trip_the_same_way() {
    run(async {
        let b = bare();
        for i in 0..12 {
            failed(&b, "c", "file_write", &format!("f{i}.cs"));
        }
        assert_eq!(
            refused(&b, "c", "file_write", "new.cs", 0.0).unwrap().0,
            12.0
        );
        assert_eq!(refused(&b, "c", "file_write", "new.cs", COOLDOWN), None);
    });
}

// ── tool-circuit-breaker-scope.test.ts ──────────────────────────────────────────────────────

fn in_run(task_run_id: &str) -> TaskExecutionContext {
    TaskExecutionContext {
        chat_id: "chat1".to_owned(),
        task_run_id: Some(task_run_id.to_owned()),
        ..TaskExecutionContext::default()
    }
}

/// One failing call, counted in the scope the run gives.
fn fail_in_scope(o: &Orchestrator) {
    let (scope, _) = o.tool_breaker_scope("chat1");
    failed(o, &scope, "file_read", "a.cs");
}

#[test]
fn a_background_run_leaves_no_breaker_or_artifact_match_entries_behind() {
    run(async {
        // The artifact matches live in the same per-run state the release drops; only the second
        // half writes them.
        let o = bare();
        let inner = o.clone();
        o.clone()
            .with_task_execution_context(in_run("bg-run-1"), move || async move {
                fail_in_scope(&inner);
                assert_eq!(inner.breaker_scopes_for_tests(), 1);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(o.breaker_scopes_for_tests(), 0);
    });
}

#[test]
fn a_nested_scope_for_the_same_run_does_not_release_the_outer_runs_state() {
    run(async {
        let o = bare();
        let inner = o.clone();
        o.clone()
            .with_task_execution_context(in_run("route-run"), move || async move {
                let nested = inner.clone();
                inner
                    .clone()
                    .with_task_execution_context(in_run("route-run"), move || async move {
                        fail_in_scope(&nested);
                        Ok(())
                    })
                    .await?;
                assert_eq!(inner.breaker_scopes_for_tests(), 1);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(o.breaker_scopes_for_tests(), 0);
    });
}

#[test]
fn a_successful_call_does_not_create_a_breaker_scope() {
    run(async {
        let o = bare();
        o.track_tool_error("chat1", "file_read", false, Some(&JsString::from("a.cs")));
        assert_eq!(o.breaker_scopes_for_tests(), 0);
    });
}

// ── tool-offered-now.test.ts, worker-tool-offer.test.ts ─────────────────────────────────────

type Registry = Rc<RefCell<hashlink::LinkedHashMap<String, WorkerToolMetadata>>>;

fn availability(available: bool, reason: Option<&str>) -> WorkerToolMetadata {
    WorkerToolMetadata {
        available: Some(available),
        availability_reason: reason.map(str::to_owned),
        ..WorkerToolMetadata::default()
    }
}

fn simple_tool(name: &str) -> Rc<dyn sb_contracts::agents::tools::tool_interface::ITool> {
    Tool::of(&obj(vec![
        ("name", s(name)),
        ("description", s(name)),
        (
            "inputSchema",
            obj(vec![
                ("type", s("object")),
                ("properties", Value::Object(Object::new())),
            ]),
        ),
    ]))
}

/// An orchestrator that reads availability from `registry`.
fn over(registry: Option<Registry>) -> Rc<Orchestrator> {
    let mut opts = options(
        Rc::new(Providers(Scripted::silent())),
        Vec::new(),
        Rc::default(),
        "/project",
    );
    opts.live_tool_metadata = registry;
    Orchestrator::new(opts).unwrap()
}

#[test]
fn answers_not_offered_for_a_name_nothing_registered() {
    run(async {
        let answer = over(None).tool_offered_now("unity_tool_that_does_not_exist");
        assert!(!answer.offered);
        assert!(answer.reason.unwrap().contains("not a tool this run has"));
    });
}

#[test]
fn answers_offered_for_a_tool_the_run_actually_carries() {
    run(async {
        let o = over(None);
        o.put_tool_for_tests(
            simple_tool("unity_scene_build"),
            WorkerToolMetadata::default(),
        );
        assert!(o.tool_offered_now("unity_scene_build").offered);
        assert!(has(&o.offered_tool_names(), "unity_scene_build"));
    });
}

#[test]
fn reports_a_bridge_gated_tools_own_reason_when_one_is_recorded() {
    run(async {
        let o = over(None);
        o.put_tool_for_tests(
            simple_tool("unity_create_scene"),
            availability(false, Some("the Unity bridge is not connected")),
        );
        let answer = o.tool_offered_now("unity_create_scene");
        assert!(!answer.offered);
        assert_eq!(
            answer.reason.as_deref(),
            Some("the Unity bridge is not connected")
        );
    });
}

#[test]
fn follows_the_registrys_map_when_the_bridge_comes_back() {
    run(async {
        let registry = Registry::default();
        let set = |available, reason| {
            registry.borrow_mut().replace(
                "unity_create_scene".to_owned(),
                availability(available, reason),
            );
        };
        set(false, Some("Bridge disconnected"));
        let o = over(Some(registry.clone()));
        o.put_tool_for_tests(
            simple_tool("unity_create_scene"),
            availability(false, Some("Bridge disconnected")),
        );
        let answer = o.tool_offered_now("unity_create_scene");
        assert_eq!(
            (answer.offered, answer.reason.as_deref()),
            (false, Some("Bridge disconnected"))
        );
        set(true, None);
        assert!(o.tool_offered_now("unity_create_scene").offered);
        set(false, Some("the editor went away again"));
        let answer = o.tool_offered_now("unity_create_scene");
        assert_eq!(
            (answer.offered, answer.reason.as_deref()),
            (false, Some("the editor went away again"))
        );
    });
}

#[test]
fn keeps_a_tool_the_registry_does_not_know_at_its_own_recorded_availability() {
    run(async {
        let o = over(Some(Registry::default()));
        o.put_tool_for_tests(
            simple_tool("unity_local_only"),
            availability(false, Some("no local model is installed")),
        );
        let answer = o.tool_offered_now("unity_local_only");
        assert_eq!(
            (answer.offered, answer.reason.as_deref()),
            (false, Some("no local model is installed"))
        );
    });
}

/// The names in the worker's list after the registry says `available` of the one tool.
fn shown(o: &Orchestrator, registry: &Registry, available: bool) -> bool {
    registry.borrow_mut().replace(
        "unity_scene_analyze".to_owned(),
        WorkerToolMetadata {
            read_only: Some(true),
            requires_bridge: Some(true),
            ..availability(available, None)
        },
    );
    o.build_worker_tool_definitions()
        .unwrap()
        .iter()
        .any(|d| d.name == "unity_scene_analyze")
}

fn analyzer(registry: &Registry) -> Rc<Orchestrator> {
    let o = over(Some(registry.clone()));
    o.put_tool_for_tests(
        simple_tool("unity_scene_analyze"),
        WorkerToolMetadata::default(),
    );
    o
}

#[test]
fn gains_a_tool_when_its_bridge_connects_after_the_orchestrator_was_built() {
    run(async {
        let registry = Registry::default();
        let o = analyzer(&registry);
        assert!(!shown(&o, &registry, false));
        assert!(shown(&o, &registry, true));
    });
}

#[test]
fn loses_a_tool_when_its_bridge_drops() {
    run(async {
        let registry = Registry::default();
        let o = analyzer(&registry);
        assert!(shown(&o, &registry, true));
        assert!(!shown(&o, &registry, false));
    });
}

// ── vault-usage-hint.test.ts, framework-prompt-propagation.test.ts ──────────────────────────

fn prompt_over(registry: Option<VaultRegistry>) -> Rc<Orchestrator> {
    let mut opts = options(
        Rc::new(Providers(Scripted::silent())),
        Vec::new(),
        Rc::default(),
        "/tmp/test-project",
    );
    opts.vault_registry = registry;
    Orchestrator::new(opts).unwrap()
}

fn prompt_of(o: &Orchestrator) -> String {
    o.system_prompt().unwrap().to_string_lossy()
}

/// A registry holding one vault at the project, listing `files`.
fn project_vault(files: &[&str]) -> VaultRegistry {
    let registry = VaultRegistry::new();
    register(
        &registry,
        &obj(vec![
            ("id", s("unity:test")),
            ("root", s("/tmp/test-project")),
            ("files", Value::Array(files.iter().map(|f| s(f)).collect())),
        ]),
    );
    registry
}

const CORE_FILE: &str = "Packages/Submodules/Strada.Core/Runtime/Modules/ModuleConfig.cs";

#[test]
fn counts_the_projects_own_indexed_files_not_the_registrys_existence() {
    run(async {
        let o = prompt_over(Some(project_vault(&[
            "Assets/Modules/ApiaryModule/Scripts/HiveState.cs",
            "Assets/Modules/ApiaryModule/Scripts/NectarLedger.cs",
            CORE_FILE,
        ])));
        let prompt = prompt_of(&o);
        assert!(prompt.contains("indexed in the vault: 3 files"));
        assert!(prompt.contains("1 framework source file"));
    });
}

#[test]
fn warns_the_agent_off_when_the_project_vault_is_empty() {
    run(async {
        let prompt = prompt_of(&prompt_over(Some(project_vault(&[]))));
        assert!(sb_js::to_lower_case(&prompt).contains("not indexed"));
    });
}

#[test]
fn says_nothing_when_no_vault_owns_the_project_path() {
    run(async {
        let prompt = prompt_of(&prompt_over(Some(VaultRegistry::new())));
        assert!(sb_js::to_lower_case(&prompt).contains("not indexed"));
    });
}

// "moves from not registered, to indexing, to the real counts" is in the world replay.

struct Knowledge(&'static str);

impl sb_agent::agents::orchestrator::FrameworkKnowledge for Knowledge {
    fn build_framework_knowledge_section(
        &self,
    ) -> Result<Option<JsString>, sb_agent::error::AgentError> {
        Ok(Some(JsString::from(format!(
            "## Framework Knowledge\n{}",
            self.0
        ))))
    }
    fn get_last_trim(
        &self,
    ) -> Option<sb_codeintel::intelligence::framework::framework_prompt_generator::Trim> {
        None
    }
}

#[test]
fn an_orchestrator_without_a_generator_falls_back_to_the_static_prompt() {
    run(async {
        assert!(!prompt_of(&prompt_over(None)).contains("MARKER-A"));
    });
}

#[test]
fn setting_a_generator_puts_the_live_framework_section_into_the_prompt() {
    run(async {
        let o = prompt_over(None);
        o.set_framework_prompt_generator(Rc::new(Knowledge("MARKER-A")))
            .unwrap();
        assert!(prompt_of(&o).contains("MARKER-A"));
    });
}

/// `framework-prompt-propagation.test.ts`: the engine is given the accessor, not nothing.
#[test]
fn provides_project_path_without_which_the_module_gate_is_inert() {
    run(async {
        let shell = EngineShell(prompt_over(None));
        assert_eq!(
            SetupDeps::project_path(&shell).as_deref(),
            Some("/tmp/test-project")
        );
    });
}
