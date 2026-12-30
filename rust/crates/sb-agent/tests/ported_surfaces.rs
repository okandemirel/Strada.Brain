//! Cases of the original's orchestrator tests whose subject is in this half of the class. Each
//! test's name is the case's title.

#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::vault::register;
use common::*;
use sb_agent::agents::orchestrator::{
    ComplexityThreshold, Orchestrator, SupervisorAdmissionDecision, SupervisorAdmissionRequest,
    build_user_content, is_install_consent,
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
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::TempDir;
use sb_retrieval::vault::vault_registry::VaultRegistry;

fn run(body: impl std::future::Future<Output = ()> + 'static) {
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
    // Outside the project: the folder holds only what the case names.
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/offer.log", logs.path())).unwrap();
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
