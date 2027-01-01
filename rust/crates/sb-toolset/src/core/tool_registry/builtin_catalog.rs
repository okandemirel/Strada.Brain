//! `registerBuiltinTools`, in its order.

use std::io::Read;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sb_browser::agents::tools::browser_automation::BrowserAutomationTool;
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::tool_registry_types::{ToolCategories, ToolCategory};
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::rag::traits::IRAGPipeline;
use sb_contracts::traits::ToolCatalogRegisterOrUpdateMetadata as PartialToolMetadata;
use sb_extensions::agents::tools::dynamic::create_skill::CreateSkillTool;
use sb_js::JsString;
use sb_log::get_logger;
use sb_records::dashboard::metrics::MemoryStats;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::yield_now;
use sb_speech::agents::tools::speech_to_text::SpeechToTextTool;
use sb_tools::agents::tools::agent_status::{AgentStatusTool, Getter, SnapshotSource};
use sb_tools::agents::tools::ask_user::AskUserTool;
use sb_tools::agents::tools::code_quality::CodeQualityTool;
use sb_tools::agents::tools::code_search::CodeSearchTool;
use sb_tools::agents::tools::create_personality::CreatePersonalityTool;
use sb_tools::agents::tools::dotnet::build_tool::DotnetBuildTool;
use sb_tools::agents::tools::dotnet::test_tool::DotnetTestTool;
use sb_tools::agents::tools::file_edit::FileEditTool;
use sb_tools::agents::tools::file_manage::{
    FileDeleteDirectoryTool, FileDeleteTool, FileRenameTool,
};
use sb_tools::agents::tools::file_read::FileReadTool;
use sb_tools::agents::tools::file_write::FileWriteTool;
use sb_tools::agents::tools::git::GitCommitTool;
use sb_tools::agents::tools::git::GitStashTool;
use sb_tools::agents::tools::git::{GitBranchListTool, GitBranchTool, GitPushTool};
use sb_tools::agents::tools::git::{GitDiffTool, GitLogTool, GitStatusTool};
use sb_tools::agents::tools::learning_stats::{
    AggregationSource, LearningStatsSource, LearningStatsTool,
};
use sb_tools::agents::tools::memory_search::MemorySearchTool;
use sb_tools::agents::tools::obsidian_append_tool::ObsidianAppendTool;
use sb_tools::agents::tools::obsidian_search_tool::ObsidianSearchTool;
use sb_tools::agents::tools::rag_index::RAGIndexTool;
use sb_tools::agents::tools::search::{GlobSearchTool, GrepSearchTool, ListDirectoryTool};
use sb_tools::agents::tools::shell_exec::ShellExecTool;
use sb_tools::agents::tools::show_plan::ShowPlanTool;
use sb_tools::agents::tools::switch_personality::SwitchPersonalityTool;
use sb_tools::agents::tools::vault_graph_explore_tool::VaultGraphExploreTool;
use sb_tools::agents::tools::vault_init_tool::VaultInitTool;
use sb_tools::agents::tools::vault_search_tool::VaultSearchTool;
use sb_tools::agents::tools::vault_status_tool::VaultStatusTool;
use sb_tools::agents::tools::vault_sync_tool::VaultSyncTool;
use sb_tools::agents::tools::vault_write_note_tool::VaultWriteNoteTool;
use sb_unity::agents::tools::strada::analyze_project::AnalyzeProjectTool;
use sb_unity::agents::tools::strada::component_create::ComponentCreateTool;
use sb_unity::agents::tools::strada::mediator_create::MediatorCreateTool;
use sb_unity::agents::tools::strada::module_create::ModuleCreateTool;
use sb_unity::agents::tools::strada::system_create::SystemCreateTool;
use sb_unity::agents::tools::unity::audio_generate::AudioGenerateTool;
use sb_unity::agents::tools::unity::delivery_measure::UnityDeliveryMeasureTool;
use sb_unity::agents::tools::unity::mesh_generate::MeshGenerateTool;
use sb_unity::agents::tools::unity::my_assets_cloud_tool::MyAssetsCloudTool;
use sb_unity::agents::tools::unity::prerender_frames::PrerenderFramesTool;
use sb_unity::agents::tools::unity::scene_binding::tools::{BindSpriteTool, PlacePrefabTool};
use sb_unity::agents::tools::unity::sprite_generate::SpriteGenerateTool;

use super::policy::empty_metadata;
use super::registry::{RegistryError, ToolRegistry};

/// `ToolRegistryOptions`.
#[derive(Default)]
pub struct ToolRegistryOptions {
    pub memory_manager: Option<Rc<dyn IMemoryManager>>,
    pub rag_pipeline: Option<Rc<dyn IRAGPipeline>>,
    pub metrics_collector: Option<Rc<dyn SnapshotSource>>,
    pub learning_storage: Option<Rc<dyn LearningStatsSource>>,
    pub metrics_storage: Option<Rc<dyn AggregationSource>>,
    pub vault_registry: Option<VaultRegistry>,
    pub get_identity_state: Option<IdentityStateSource>,
    pub get_daemon_status: Option<DaemonStatusSource>,
    /// Called when the registry comes up missing something a caller was entitled to expect. The
    /// notice reaches the boot report and the user's first message.
    pub on_degraded: Option<DegradedSink>,
}

pub type IdentityStateSource =
    Rc<dyn Fn() -> Result<Option<sb_records::identity::identity_state::IdentityState>, AppError>>;
pub type DaemonStatusSource = Rc<
    dyn Fn() -> Result<Option<sb_contracts::daemon::daemon_types::DaemonStatusSnapshot>, AppError>,
>;
pub type DegradedSink = Rc<dyn Fn(&JsString) -> Result<(), AppError>>;

/// What a tool is registered with: `dangerous`, `requiresConfirmation` and `readOnly`, each
/// only where the original writes it.
fn traits(
    category: ToolCategory,
    dangerous: bool,
    confirm: Option<bool>,
    read_only: bool,
) -> PartialToolMetadata {
    PartialToolMetadata {
        category: Some(category),
        dangerous: Some(dangerous),
        requires_confirmation: confirm,
        read_only: Some(read_only),
        ..empty_metadata()
    }
}

/// Reads only.
fn read(category: ToolCategory) -> PartialToolMetadata {
    traits(category, false, None, true)
}

/// Dangerous, asks first.
fn write(category: ToolCategory) -> PartialToolMetadata {
    traits(category, true, Some(true), false)
}

impl ToolRegistry {
    pub(super) fn register_builtin_tools(
        &self,
        options: &ToolRegistryOptions,
        config: &Config,
    ) -> Result<(), RegistryError> {
        use ToolCategories::{
            BROWSER, CODE, CUSTOM, DOTNET, FILE, GIT, INTROSPECTION, MEMORY, SEARCH, SHELL, STRADA,
        };
        let add = |tool: Rc<dyn ITool>, metadata: PartialToolMetadata| {
            self.register(tool, Some(metadata))
        };

        // Vault tools, gated on the registry's presence.
        if let Some(vaults) = &options.vault_registry {
            add(Rc::new(VaultInitTool::new(vaults.clone())), write(MEMORY))?;
            add(Rc::new(VaultSyncTool::new(vaults.clone())), write(MEMORY))?;
            add(Rc::new(VaultStatusTool::new(vaults.clone())), read(MEMORY))?;
            add(Rc::new(VaultSearchTool::new()), read(MEMORY))?;
            add(Rc::new(VaultGraphExploreTool::new()), read(MEMORY))?;
            add(Rc::new(VaultWriteNoteTool::new()), write(MEMORY))?;
            add(
                Rc::new(ObsidianSearchTool::new(vaults.clone())),
                read(MEMORY),
            )?;
            add(
                Rc::new(ObsidianAppendTool::new(vaults.clone())),
                write(MEMORY),
            )?;
        }

        // The delivery gate's own measurement, read-only.
        add(Rc::new(UnityDeliveryMeasureTool), read(STRADA))?;

        // File operations.
        add(Rc::new(FileReadTool), read(FILE))?;
        add(Rc::new(FileWriteTool), write(FILE))?;
        add(Rc::new(FileEditTool), write(FILE))?;
        add(Rc::new(FileDeleteTool), write(FILE))?;
        add(Rc::new(FileRenameTool), write(FILE))?;
        add(Rc::new(FileDeleteDirectoryTool), write(FILE))?;

        // Search operations.
        add(Rc::new(GlobSearchTool), read(SEARCH))?;
        add(Rc::new(GrepSearchTool::default()), read(SEARCH))?;
        add(Rc::new(ListDirectoryTool), read(SEARCH))?;

        // Strada-specific.
        let memory = options.memory_manager.clone();
        add(Rc::new(AnalyzeProjectTool::new(memory)), read(STRADA))?;
        add(Rc::new(ModuleCreateTool), write(STRADA))?;
        add(Rc::new(ComponentCreateTool), write(STRADA))?;
        add(Rc::new(MediatorCreateTool), write(STRADA))?;
        add(Rc::new(SystemCreateTool), write(STRADA))?;
        add(Rc::new(SpriteGenerateTool::default()), write(STRADA))?;
        add(Rc::new(MeshGenerateTool::default()), write(STRADA))?;
        add(Rc::new(AudioGenerateTool), write(STRADA))?;
        add(Rc::new(BindSpriteTool), write(STRADA))?;
        add(Rc::new(PlacePrefabTool), write(STRADA))?;
        // Not read-only: 'download' writes packages into Unity's Asset Store cache.
        add(
            Rc::new(MyAssetsCloudTool::default()),
            traits(STRADA, false, Some(true), false),
        )?;
        add(Rc::new(PrerenderFramesTool::new()), write(STRADA))?;

        // Code quality.
        add(Rc::new(CodeQualityTool), read(CODE))?;

        // Shell operations, gated on SHELL_ENABLED.
        if config.shell_enabled {
            add(Rc::new(ShellExecTool::new()), write(SHELL))?;
        } else {
            let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
            let _ = logger.info("shell_exec not registered (SHELL_ENABLED=false)", None);
        }

        // Git operations.
        add(Rc::new(GitStatusTool::new()), read(GIT))?;
        add(Rc::new(GitDiffTool::new()), read(GIT))?;
        add(Rc::new(GitLogTool::new()), read(GIT))?;
        add(Rc::new(GitCommitTool::new()), write(GIT))?;
        // git_branch runs `git checkout [-b]`, which rewrites the working tree.
        add(Rc::new(GitBranchTool::new()), write(GIT))?;
        // Listing branches is a read, so it is registered on its own name.
        add(Rc::new(GitBranchListTool::new()), read(GIT))?;
        add(Rc::new(GitPushTool::new()), write(GIT))?;
        add(Rc::new(GitStashTool::new()), write(GIT))?;

        // .NET operations: available only where the dotnet CLI is installed.
        let dotnet = (self.inner.host.dotnet_available)();
        let dotnet_traits = || PartialToolMetadata {
            available: Some(dotnet),
            availability_reason: (!dotnet).then(|| "dotnet CLI not found in PATH".to_owned()),
            ..read(DOTNET)
        };
        add(Rc::new(DotnetBuildTool::new()), dotnet_traits())?;
        add(Rc::new(DotnetTestTool::new()), dotnet_traits())?;

        // Memory operations.
        if let Some(memory) = &options.memory_manager {
            add(Rc::new(MemorySearchTool::new(memory.clone())), read(MEMORY))?;
        }

        // RAG operations.
        if let Some(rag) = &options.rag_pipeline {
            add(Rc::new(CodeSearchTool::new(rag.clone())), read(SEARCH))?;
            add(
                Rc::new(RAGIndexTool::new(rag.clone())),
                traits(SEARCH, false, None, false),
            )?;
        }

        // Introspection tools (they degrade when their dependencies are unavailable).
        if let Some(metrics) = &options.metrics_collector {
            add(
                Rc::new(self.agent_status_tool(metrics.clone(), options)),
                read(INTROSPECTION),
            )?;
        }
        add(
            Rc::new(LearningStatsTool::new(
                options.learning_storage.clone(),
                options.metrics_storage.clone(),
            )),
            read(INTROSPECTION),
        )?;

        // Control-plane interaction tools.
        let control_plane = || PartialToolMetadata {
            control_plane_only: Some(true),
            ..read(INTROSPECTION)
        };
        add(Rc::new(AskUserTool), control_plane())?;
        add(Rc::new(ShowPlanTool), control_plane())?;
        add(
            Rc::new(SwitchPersonalityTool),
            traits(INTROSPECTION, false, None, false),
        )?;
        add(
            Rc::new(CreatePersonalityTool),
            traits(INTROSPECTION, false, None, false),
        )?;

        // Dynamic tool/skill creation.
        add(
            Rc::new(CreateSkillTool::new((self.inner.host.create_skill)())),
            traits(CUSTOM, false, None, false),
        )?;

        // Browser automation, loaded later.
        let registry = self.clone();
        self.defer(async move {
            // `await import("../agents/tools/browser-automation.js")`.
            yield_now().await;
            let built = (registry.inner.host.browser)()
                .and_then(BrowserAutomationTool::new)
                .map_err(RegistryError::from)
                .and_then(|tool| {
                    registry.register(Rc::new(tool), Some(traits(BROWSER, true, None, false)))
                });
            let Err(error) = built else {
                return Ok(());
            };
            let mut error = AppError::from(error);
            // A missing optional dependency is expected, and swallowed.
            if missing_dependency(&error.message) {
                return Ok(());
            }
            error.message = format!("browser-automation: {}", error.message);
            Err(error)
        });

        // Speech-to-text, where there is an OpenAI API key.
        if let Some(key) = (self.inner.host.openai_api_key)().filter(|key| !key.is_empty()) {
            let registry = self.clone();
            self.defer(async move {
                // `await import("../agents/tools/speech-to-text.js")`.
                yield_now().await;
                let built = (registry.inner.host.speech)()
                    .map_err(RegistryError::from)
                    .and_then(|net| {
                        registry
                            .register(Rc::new(SpeechToTextTool::new(net, key)), Some(read(CUSTOM)))
                    });
                built.map_err(|error| {
                    let mut error = AppError::from(error);
                    error.message = format!("speech-to-text: {}", error.message);
                    error
                })
            });
        }
        Ok(())
    }

    fn agent_status_tool(
        &self,
        metrics: Rc<dyn SnapshotSource>,
        options: &ToolRegistryOptions,
    ) -> AgentStatusTool {
        // The closures of the original hold the registry; here it is held weakly, since the
        // registry holds the tool.
        let names = |registry: std::rc::Weak<super::registry::Inner>| {
            move || {
                registry
                    .upgrade()
                    .map(|inner| ToolRegistry::from_inner(inner).get_available_tool_names())
                    .unwrap_or_default()
            }
        };
        let count = names(Rc::downgrade(&self.inner));
        let listed = names(Rc::downgrade(&self.inner));
        let memory_stats = options.memory_manager.clone().map(|memory| {
            Box::new(move || {
                let stats = memory.get_stats()?;
                Ok(Some(MemoryStats {
                    total_entries: stats.total_entries,
                    has_analysis_cache: stats.has_analysis_cache,
                }))
            }) as Getter<Option<MemoryStats>>
        });
        AgentStatusTool::new(
            metrics,
            Box::new(move || Ok(count().len() as f64)),
            Box::new(move || Ok(listed())),
            memory_stats,
            options
                .get_identity_state
                .clone()
                .map(|get| Box::new(move || get()) as Getter<_>),
            options
                .get_daemon_status
                .clone()
                .map(|get| Box::new(move || get()) as Getter<_>),
        )
    }
}

/// `/Cannot find (module|package)|MODULE_NOT_FOUND/i`.
fn missing_dependency(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    [
        "cannot find module",
        "cannot find package",
        "module_not_found",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

/// What the timeout of `execFileSync` sends.
#[cfg(unix)]
#[allow(unsafe_code)]
fn terminate(child: &mut std::process::Child) {
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: the child has not been waited for, so the pid is still its own.
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
}

#[cfg(not(unix))]
fn terminate(child: &mut std::process::Child) {
    let _ = child.kill();
}

/// `maxBuffer` of `execFileSync`.
const MAX_BUFFER: u64 = 1024 * 1024;

/// `execFileSync("dotnet", ["--version"], { stdio: "pipe", timeout: 5_000 })` does not throw.
pub fn is_dotnet_cli_available() -> bool {
    runs("dotnet", Duration::from_secs(5))
}

pub(super) fn runs(program: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut command = Command::new(program);
    sb_log::runtime_paths::apply_env(&mut command);
    let Ok(mut child) = command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        return false;
    };
    // Each pipe is read on a thread of its own, so that a full one cannot hold the call.
    let (send, read) = mpsc::channel();
    let pipes: [Option<Box<dyn Read + Send>>; 2] = [
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    ];
    for pipe in pipes.into_iter().flatten() {
        let send = send.clone();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let whole = pipe.take(MAX_BUFFER + 1).read_to_end(&mut bytes).is_ok();
            let _ = send.send(whole && bytes.len() as u64 <= MAX_BUFFER);
        });
    }
    drop(send);
    let mut within = true;
    for _ in 0..2 {
        let left = deadline.saturating_duration_since(Instant::now());
        within &= read.recv_timeout(left).unwrap_or(false);
    }
    while within && Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => std::thread::sleep(Duration::from_millis(1)),
            Err(_) => return false,
        }
    }
    terminate(&mut child);
    let _ = child.wait();
    false
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_missing_optional_dependency_is_told_by_its_text_in_any_case() {
        assert!(missing_dependency("Cannot find module 'playwright'"));
        assert!(missing_dependency(
            "CANNOT FIND PACKAGE 'ws' imported from x"
        ));
        assert!(missing_dependency("code: module_not_found"));
        assert!(!missing_dependency("Cannot find the browser"));
        assert!(!missing_dependency(
            "Tool 'browser_automation' is already registered"
        ));
    }

    /// `--version` of a script of the test's own, never of an installed tool.
    #[cfg(unix)]
    #[test]
    fn a_program_runs_when_it_ends_well_in_time_and_within_the_buffer() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("sb-toolset-runs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = |name: &str, body: &str| {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path.to_str().unwrap().to_owned()
        };
        let long = Duration::from_secs(20);

        assert!(runs(&script("good", r#"test "$1" = --version"#), long));
        assert!(runs(&script("loud", "echo warning >&2"), long));
        assert!(!runs(&script("bad", "exit 1"), long));
        assert!(!runs(
            &script("slow", "exec sleep 30"),
            Duration::from_millis(200)
        ));
        assert!(!runs(&script("big", "head -c 2000000 /dev/zero"), long));
        assert!(!runs(dir.join("absent").to_str().unwrap(), long));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
