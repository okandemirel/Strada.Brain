//! The cases of `src/core/boot-report.test.ts`. The original runs with the checkout as the
//! install root; here the files the report reads under its config root are in a folder of the
//! test's own, so no case takes a marker the checkout holds.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_app::core::boot_report::{
    CapabilitySnapshotOptions, EmbeddingState, EmbeddingStatusLike, HealthStatus, McpLoadFailure,
    RefusedCopy, StradaMcpRuntimeStatusLike, SupervisorWired, Surroundings, VaultRetrieval,
    build_boot_report, build_capability_snapshot, collect_config_warnings, summarize_boot_report,
    summarize_capability_health,
};
use sb_config::config::config::load_config;
use sb_config::config::config_types::Config;
use sb_config::config::strada_deps::{
    StradaDepInstallSource, StradaDepsStatus, StradaFrameworkCheckout,
};
use sb_js::json::Value;
use sb_log::runtime_paths::Env;
use sb_replay::TempDir;
use sb_values::common::capability_contract::{
    BootReport, BootStageId, BootStageStatus, CapabilityDescriptor, CapabilityStatus as Status,
    CapabilityTier as Tier, CapabilityTruth as Truth,
};

const STREAMING: &str =
    "Streaming enabled but primary provider may not support it — will fall back to non-streaming";
const HASH_RAG: &str = "RAG enabled but no embedding provider available — using hash fallback embeddings (retrieval is non-semantic)";
const NO_MEMORY: &str = "Memory is disabled — conversations will not be persisted across sessions";

/// The original's `makeConfig`: what the report reads of it, on top of a loaded configuration.
struct World {
    dir: TempDir,
    config: Config,
}

impl World {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.join("project/Assets")).unwrap();
        let env: Env = [
            ("GEMINI_API_KEY".to_owned(), "gem-key".to_owned()),
            ("PROVIDER_CHAIN".to_owned(), "gemini".to_owned()),
            ("UNITY_PROJECT_PATH".to_owned(), dir.join("project")),
        ]
        .into_iter()
        .collect();
        let mut config = (*load_config(Some(&env)).unwrap()).clone();
        config.telegram.bot_token = None;
        config.discord.bot_token = None;
        config.slack.bot_token = None;
        config.teams.app_id = None;
        config.dashboard.enabled = true;
        config.rag.enabled = true;
        config.vault.enabled = false;
        config.memory.enabled = false;
        config.streaming_enabled = true;
        config.agent.enabled = false;
        config.delegation.enabled = false;
        config.deployment.enabled = false;
        config.supervisor.enabled = false;
        World { dir, config }
    }

    fn surroundings(&self) -> Surroundings {
        Surroundings {
            env: [
                ("STRADA_INSTALL_ROOT".to_owned(), self.dir.path()),
                ("STRADA_SOURCE_CHECKOUT".to_owned(), "true".to_owned()),
            ]
            .into_iter()
            .collect(),
            module_dir: self.dir.join("dist/core"),
        }
    }

    fn options(&self, channel_type: &str) -> CapabilitySnapshotOptions<'_> {
        let mut options =
            CapabilitySnapshotOptions::new(&self.config, self.surroundings(), channel_type);
        // `process.cwd()` of the original's tests: this repository.
        options.install_root = Some(concat!(env!("CARGO_MANIFEST_DIR"), "/../../..").to_owned());
        options
    }
}

fn embedding_active() -> Option<EmbeddingStatusLike> {
    Some(EmbeddingStatusLike {
        state: EmbeddingState::Active,
        verified: true,
        using_hash_fallback: false,
        notice: None,
    })
}

fn embedding_degraded() -> Option<EmbeddingStatusLike> {
    Some(EmbeddingStatusLike {
        state: EmbeddingState::Degraded,
        verified: false,
        using_hash_fallback: true,
        notice: None,
    })
}

fn healthy<'a>(world: &'a World) -> CapabilitySnapshotOptions<'a> {
    let mut o = world.options("web");
    o.channel_healthy = Some(true);
    o.provider_healthy = Some(true);
    o.embedding_status = embedding_active();
    o
}

fn find<'a>(capabilities: &'a [CapabilityDescriptor], id: &str) -> &'a CapabilityDescriptor {
    capabilities.iter().find(|c| c.id == id).unwrap()
}

fn snapshot(options: &CapabilitySnapshotOptions<'_>, id: &str) -> CapabilityDescriptor {
    find(&build_capability_snapshot(options), id).clone()
}

fn report_of(options: &CapabilitySnapshotOptions<'_>) -> BootReport {
    build_boot_report(options, Some(Vec::new()))
}

fn stage_detail(report: &BootReport, id: BootStageId) -> String {
    report
        .stages
        .iter()
        .find(|s| s.id == id)
        .unwrap()
        .detail
        .clone()
}

#[test]
fn marks_protected_surfaces_active_while_keeping_multi_agent_opt_in() {
    let world = World::new();
    let capabilities = build_capability_snapshot(&healthy(&world));
    let web = find(&capabilities, "web-surface");
    assert_eq!((web.tier, web.status), (Tier::Production, Status::Active));
    let multi = find(&capabilities, "multi-agent");
    assert_eq!(
        (multi.tier, multi.status),
        (Tier::Experimental, Status::Inactive)
    );
    let delegation = find(&capabilities, "delegation");
    assert_eq!(
        (delegation.tier, delegation.status),
        (Tier::Experimental, Status::Inactive)
    );
    assert_eq!(
        delegation.detail,
        "Disabled in current config (TASK_DELEGATION_ENABLED=false). Delegation is outside the protected recovery surface."
    );
    assert_eq!(
        find(&capabilities, "pentest-scripts").status,
        Status::Active
    );
}

#[test]
fn keeps_delegation_inactive_when_multi_agent_orchestration_is_disabled() {
    let mut world = World::new();
    world.config.delegation.enabled = true;
    let delegation = snapshot(&healthy(&world), "delegation");
    assert_eq!(delegation.status, Status::Inactive);
    assert_eq!(
        delegation.detail,
        "Delegation is configured, but multi-agent orchestration is disabled, so it will not initialize in this runtime."
    );
}

#[test]
fn warns_when_deployment_is_enabled_but_not_wired_into_the_runtime() {
    let mut world = World::new();
    world.config.deployment.enabled = true;
    let capabilities = build_capability_snapshot(&world.options("cli"));
    assert_eq!(
        summarize_capability_health(&capabilities).status,
        HealthStatus::Warn
    );
}

#[test]
fn degrades_the_provider_stage_when_the_health_probe_fails() {
    let world = World::new();
    let mut o = world.options("web");
    o.channel_healthy = Some(true);
    o.provider_healthy = Some(false);
    let report = build_boot_report(&o, Some(vec!["Provider health check failed.".to_owned()]));
    let providers = report
        .stages
        .iter()
        .find(|s| s.id == BootStageId::Providers)
        .unwrap();
    assert_eq!(providers.status, BootStageStatus::Degraded);
}

fn warnings_with(
    world: &World,
    supports_streaming: Option<bool>,
    embedding: Option<EmbeddingStatusLike>,
) -> Vec<String> {
    let mut o = world.options("web");
    o.primary_provider_supports_streaming = supports_streaming;
    o.embedding_status = embedding;
    collect_config_warnings(&o)
}

fn has(warnings: &[String], text: &str) -> bool {
    warnings.iter().any(|w| w == text)
}

#[test]
fn warns_when_streaming_is_enabled_but_primary_provider_does_not_support_it() {
    let world = World::new();
    assert!(has(&warnings_with(&world, Some(false), None), STREAMING));
}

#[test]
fn does_not_warn_about_streaming_when_provider_supports_it() {
    let world = World::new();
    assert!(!has(&warnings_with(&world, Some(true), None), STREAMING));
}

#[test]
fn the_provider_stage_says_when_streaming_enabled_false_turned_provider_streaming_off_n_3() {
    let detail_for = |streaming_enabled| {
        let mut world = World::new();
        world.config.streaming_enabled = streaming_enabled;
        let report = build_boot_report(&world.options("web"), None);
        stage_detail(&report, BootStageId::Providers)
    };
    assert!(detail_for(false).contains("Provider streaming is off (STREAMING_ENABLED=false)"));
    assert!(!detail_for(true).contains("streaming"));
}

#[test]
fn does_not_warn_about_streaming_when_streaming_is_disabled() {
    let mut world = World::new();
    world.config.streaming_enabled = false;
    assert!(!has(&warnings_with(&world, Some(false), None), STREAMING));
}

#[test]
fn warns_when_rag_is_enabled_but_using_hash_fallback_embeddings() {
    let world = World::new();
    assert!(has(
        &warnings_with(&world, None, embedding_degraded()),
        HASH_RAG
    ));
}

#[test]
fn does_not_warn_about_rag_when_embeddings_are_healthy() {
    let world = World::new();
    assert!(!has(
        &warnings_with(&world, None, embedding_active()),
        HASH_RAG
    ));
}

#[test]
fn warns_when_memory_is_disabled() {
    let world = World::new();
    assert!(has(&warnings_with(&world, None, None), NO_MEMORY));
}

#[test]
fn does_not_warn_when_memory_is_enabled() {
    let mut world = World::new();
    world.config.memory.enabled = true;
    assert!(!has(&warnings_with(&world, None, None), NO_MEMORY));
}

#[test]
fn returns_no_warnings_when_config_is_well_matched() {
    let mut world = World::new();
    world.config.memory.enabled = true;
    assert_eq!(
        warnings_with(&world, Some(true), embedding_active()),
        Vec::<String>::new()
    );
}

#[test]
fn includes_config_warnings_in_boot_report_startup_notices() {
    let world = World::new();
    let mut o = world.options("web");
    o.primary_provider_supports_streaming = Some(false);
    o.embedding_status = embedding_degraded();
    let report = build_boot_report(&o, Some(vec!["Existing notice".to_owned()]));
    for notice in ["Existing notice", STREAMING, HASH_RAG] {
        assert!(has(&report.startup_notices, notice), "{notice}");
    }
}

#[test]
fn reads_degraded_not_clean_when_the_supervisor_is_enabled_but_was_not_wired() {
    let mut world = World::new();
    world.config.supervisor.enabled = true;
    let mut o = world.options("web");
    o.channel_healthy = Some(true);
    o.supervisor_wired = Some(SupervisorWired::No);
    let report = report_of(&o);
    assert_eq!(
        find(&report.capabilities, "supervisor").status,
        Status::Degraded
    );
    let summary = summarize_boot_report(&report);
    assert!(summary.contains("warnings"), "{summary}");
    assert!(summary.contains("Supervisor"), "{summary}");
}

#[test]
fn separates_a_boot_lost_it_from_nothing_measured_it_audited_2026_09_02() {
    let mut world = World::new();
    world.config.supervisor.enabled = true;
    let mut o = world.options("doctor");
    o.supervisor_wired = Some(SupervisorWired::NotMeasured);
    let not_measured = build_capability_snapshot(&o);
    let supervisor = find(&not_measured, "supervisor");
    assert_eq!(
        (supervisor.status, supervisor.truth),
        (Status::Active, Truth::Wired)
    );
    assert!(!supervisor.detail.contains("constructed;"));
    let said = supervisor.detail.to_ascii_lowercase();
    assert!(
        ["not verified", "did not boot", "not measured"]
            .iter()
            .any(|p| said.contains(p))
    );
    assert!(
        !summarize_capability_health(&not_measured)
            .detail
            .contains("Supervisor Brain")
    );
    let unreported = snapshot(&world.options("web"), "supervisor");
    assert_eq!(unreported.truth, Truth::DeclaredOnly);
}

#[test]
fn reads_active_when_the_brain_was_constructed_inactive_when_disabled_by_config() {
    let mut world = World::new();
    let status_of = |world: &World, wired| {
        let mut o = world.options("web");
        o.channel_healthy = Some(true);
        o.supervisor_wired = Some(wired);
        find(&report_of(&o).capabilities, "supervisor").status
    };
    world.config.supervisor.enabled = true;
    assert_eq!(status_of(&world, SupervisorWired::Yes), Status::Active);
    world.config.supervisor.enabled = false;
    assert_eq!(status_of(&world, SupervisorWired::No), Status::Inactive);
}

#[test]
fn is_protected_only_while_every_member_is_local_web_cli_a_telegram_member_makes_it_extended() {
    let world = World::new();
    let surface_of = |channel_type| {
        let mut o = world.options(channel_type);
        o.channel_healthy = Some(true);
        stage_detail(&build_boot_report(&o, None), BootStageId::Channel)
    };
    assert!(surface_of("web").contains("protected"));
    assert!(surface_of("web,cli").contains("protected"));
    assert!(surface_of("web,telegram").contains("extended"));
    assert!(surface_of("telegram").contains("extended"));
}

fn vault_options(world: &World, vault: Option<VaultRetrieval>) -> CapabilitySnapshotOptions<'_> {
    let mut o = world.options("web");
    o.vault_retrieval = vault;
    o
}

fn vault(registered: f64, semantic: bool, pending: Option<bool>) -> Option<VaultRetrieval> {
    Some(VaultRetrieval {
        registered,
        semantic,
        pending,
    })
}

fn warns_lexical(world: &World, v: Option<VaultRetrieval>) -> bool {
    collect_config_warnings(&vault_options(world, v))
        .iter()
        .any(|w| w.contains("LEXICAL ONLY"))
}

#[test]
fn says_lexical_only_when_the_boot_wired_a_non_semantic_store() {
    let world = World::new();
    let c = snapshot(
        &vault_options(&world, vault(2.0, false, None)),
        "codebase-vault",
    );
    assert_eq!((c.status, c.truth), (Status::Active, Truth::HealthChecked));
    assert!(c.detail.contains("Lexical only"));
    assert!(c.detail.contains("no vectors are queried"));
    assert!(c.detail.contains("2 vault(s)"));
    assert!(warns_lexical(&world, vault(2.0, false, None)));
}

#[test]
fn says_semantic_once_vectors_really_are_queried_and_warns_about_nothing_guard() {
    let world = World::new();
    let c = snapshot(
        &vault_options(&world, vault(1.0, true, None)),
        "codebase-vault",
    );
    assert_eq!(c.status, Status::Active);
    assert!(c.detail.contains("Semantic:"));
    assert!(!c.detail.contains("Lexical only"));
    assert!(!warns_lexical(&world, vault(1.0, true, None)));
}

#[test]
fn does_not_claim_a_mode_nobody_measured_and_reports_an_empty_registry_as_inactive() {
    let world = World::new();
    let c = snapshot(&vault_options(&world, None), "codebase-vault");
    assert_eq!(c.truth, Truth::DeclaredOnly);
    assert!(c.detail.contains("not measured"));
    let empty = snapshot(
        &vault_options(&world, vault(0.0, false, None)),
        "codebase-vault",
    );
    assert_eq!(empty.status, Status::Inactive);
    assert!(!warns_lexical(&world, None));
}

#[test]
fn says_the_mode_is_not_settled_yet_instead_of_claiming_no_vault_and_warns_about_nothing() {
    let world = World::new();
    let pending = vault(0.0, false, Some(true));
    let c = snapshot(&vault_options(&world, pending), "codebase-vault");
    assert_eq!(c.truth, Truth::DeclaredOnly);
    assert!(c.detail.contains("had not settled"));
    assert!(c.detail.contains("[vault] retrieval mode"));
    assert!(!warns_lexical(&world, pending));
}

fn both() -> World {
    let mut world = World::new();
    world.config.agent.enabled = true;
    world.config.delegation.enabled = true;
    world
}

#[test]
fn reads_inactive_and_names_the_daemon_when_the_daemon_off_boot_never_built_them() {
    let world = both();
    let mut o = world.options("web");
    o.channel_healthy = Some(true);
    o.daemon_mode = false;
    o.multi_agent_wired = Some(false);
    o.delegation_wired = Some(false);
    let report = report_of(&o);
    for id in ["multi-agent", "delegation"] {
        let c = find(&report.capabilities, id);
        assert_eq!(c.status, Status::Inactive);
        let after = c.detail.split_once("NOT built").map(|(_, rest)| rest);
        assert!(
            after.is_some_and(|r| r.contains("STRADA_DAEMON_ENABLED=false")),
            "{}",
            c.detail
        );
    }
}

#[test]
fn reads_active_when_the_boot_built_them_and_stays_config_read_when_nothing_measured() {
    let world = both();
    let mut o = world.options("web");
    o.daemon_mode = true;
    o.multi_agent_wired = Some(true);
    o.delegation_wired = Some(true);
    let built = build_capability_snapshot(&o);
    assert_eq!(find(&built, "multi-agent").status, Status::Active);
    assert_eq!(find(&built, "delegation").status, Status::Active);
    let unmeasured = build_capability_snapshot(&world.options("doctor"));
    assert_eq!(
        find(&unmeasured, "multi-agent").detail,
        "Multi-agent orchestration is enabled in current config."
    );
    assert_eq!(
        find(&unmeasured, "delegation").detail,
        "Delegation is enabled in current config."
    );
}

const REFUSAL: &str = "Strada.MCP at /games/test/Packages/Submodules/Strada.MCP is inside the Unity project, which the agent can modify, so it was not loaded into the Brain process. Set STRADA_MCP_ALLOW_PROJECT_LOCAL=true to trust this copy.";

fn failed(world: &World, refused: bool, detail: &str, id: &str) -> CapabilityDescriptor {
    let mut o = world.options("web");
    o.strada_mcp_load_failure = Some(McpLoadFailure {
        refused,
        detail: detail.to_owned(),
    });
    snapshot(&o, id)
}

#[test]
fn says_refused_with_the_reason_and_the_opt_in_for_a_copy_the_trust_gate_turned_away() {
    let world = World::new();
    let line = failed(&world, true, REFUSAL, "strada-mcp-runtime");
    assert_eq!(line.status, Status::Degraded);
    assert!(line.detail.to_ascii_lowercase().contains("refused"));
    assert!(line.detail.contains("STRADA_MCP_ALLOW_PROJECT_LOCAL=true"));
    assert!(!line.detail.contains("Install Strada.MCP"));
    let bridge = failed(&world, true, REFUSAL, "unity-bridge");
    assert!(bridge.detail.to_ascii_lowercase().contains("refused"));
    assert!(!bridge.detail.contains("not installed"));
}

#[test]
fn says_it_failed_to_load_not_that_it_is_missing_for_a_copy_that_threw() {
    let world = World::new();
    let line = failed(
        &world,
        false,
        "Cannot find package 'zod'",
        "strada-mcp-runtime",
    );
    assert_eq!(line.status, Status::Degraded);
    assert!(line.detail.contains("failed to load"));
    assert!(line.detail.contains("Cannot find package 'zod'"));
}

#[test]
fn says_not_installed_only_when_nothing_was_found_guard() {
    let world = World::new();
    let line = snapshot(&world.options("web"), "strada-mcp-runtime");
    assert_eq!(line.status, Status::Inactive);
    assert!(line.detail.contains("Install Strada.MCP"));
}

#[test]
fn names_the_copy_it_loaded_and_the_copy_it_refused_when_it_fell_back() {
    let world = World::new();
    let mut o = world.options("web");
    o.strada_mcp_runtime = Some(StradaMcpRuntimeStatusLike {
        installed: true,
        source_path: Some("/work/Strada.MCP".to_owned()),
        version: Some("1.0.0".to_owned()),
        tool_count: Some(111.0),
        resource_count: Some(3.0),
        prompt_count: Some(2.0),
        bridge_configured: true,
        bridge_connected: false,
        bridge_state: "disconnected".to_owned(),
        available_tool_count: 40.0,
        unavailable_tool_count: 71.0,
        install_source: Some("sibling-checkout".to_owned()),
        refused_copy: Some(RefusedCopy {
            path: "/games/test/Packages/Submodules/Strada.MCP".to_owned(),
            reason: REFUSAL.to_owned(),
        }),
        ..StradaMcpRuntimeStatusLike::default()
    });
    let line = snapshot(&o, "strada-mcp-runtime");
    assert_eq!(line.status, Status::Active);
    for text in [
        "111 tools",
        "/work/Strada.MCP (sibling-checkout)",
        "/games/test/Packages/Submodules/Strada.MCP was refused",
    ] {
        assert!(line.detail.contains(text), "{}", line.detail);
    }
}

fn modules(world: &World, deps: Option<&StradaDepsStatus>) -> CapabilityDescriptor {
    let mut o = world.options("web");
    o.strada_deps = deps;
    snapshot(&o, "strada-modules")
}

#[test]
fn reports_strada_modules_as_available_beside_the_install_not_installed_in_the_project() {
    let world = World::new();
    let deps = StradaDepsStatus {
        modules_checkout: Some(StradaFrameworkCheckout {
            path: "/work/Strada.Modules".to_owned(),
            source: StradaDepInstallSource::SiblingCheckout,
            version: Value::from("1.0.0"),
            commit: Some("abc1234".to_owned()),
        }),
        ..StradaDepsStatus::default()
    };
    let line = modules(&world, Some(&deps));
    assert_eq!(line.status, Status::Inactive);
    assert!(
        line.detail
            .contains("available (sibling abc1234), not installed in the project"),
        "{}",
        line.detail
    );
    assert!(line.detail.contains("/work/Strada.Modules"));
}

#[test]
fn reports_strada_modules_installed_absent_or_not_looked_for_three_different_lines() {
    let world = World::new();
    let deps = StradaDepsStatus {
        modules_installed: true,
        modules_path: Some("/games/test/Packages/Submodules/Strada.Modules".into()),
        modules_version: Value::from("1.0.0"),
        ..StradaDepsStatus::default()
    };
    let installed = modules(&world, Some(&deps));
    assert_eq!(
        (installed.status, installed.truth),
        (Status::Active, Truth::Wired)
    );
    assert!(installed.detail.contains("installed in the project"));
    let absent = modules(&world, Some(&StradaDepsStatus::default()));
    assert_eq!(absent.status, Status::Inactive);
    assert!(absent.detail.contains("no checkout"));
    let unmeasured = modules(&world, None);
    assert_eq!(unmeasured.truth, Truth::DeclaredOnly);
    assert!(unmeasured.detail.contains("not looked for"));
}
