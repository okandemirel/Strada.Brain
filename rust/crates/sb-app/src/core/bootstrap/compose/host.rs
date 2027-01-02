//! What the composition takes from the process it runs in.

use std::rc::Rc;

use sb_codeintel::intelligence::framework::framework_sync_pipeline::WatchFactory;
use sb_config::config::strada_deps::DepsHost;
use sb_extensions::skills::skill_manager::SkillManager;
use sb_log::runtime_paths::Env;
use sb_net::net::Fetch;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_retrieval::vault::obsidian_client::ObsidianTransport;
use sb_sqlite::Db;
use sb_toolset::core::tool_registry::ToolHost;
use sb_unity::agents::tools::strada::module_folders::LayoutFs;

use crate::core::bootstrap_channels::{ChannelHost, DashboardHost};
use crate::core::bootstrap_memory::MemoryBootDeps;
use crate::core::bootstrap_providers::{EmbeddingSource, ProviderBootDeps};
use crate::core::bootstrap_stages::stage_knowledge::OpsServers;
use crate::core::runtime_unity_project::RuntimeUnityProjectDeps;

pub struct BootHost {
    /// What the task runtime takes from the process.
    pub machine: Rc<dyn Fn() -> crate::core::auto_updater::Machine>,
    /// The folder the original module is in, `dist/core` of the install.
    pub module_dir: String,
    /// The `.env` laid over the process environment, before any skill is loaded.
    pub env: Rc<Env>,
    pub deps_host: DepsHost,
    pub unity: RuntimeUnityProjectDeps,
    pub embedding_source: EmbeddingSource,
    pub http: Rc<dyn Fetch>,
    pub provider_deps: Rc<ProviderBootDeps>,
    pub provider_health: ProviderHealthRegistry,
    pub memory_deps: Rc<MemoryBootDeps>,
    pub channel_host: Rc<ChannelHost>,
    pub dashboard_host: Rc<DashboardHost>,
    pub ops_servers: Rc<OpsServers>,
    pub tool_host: ToolHost,
    pub layout_fs: Rc<dyn LayoutFs>,
    pub watch: Rc<dyn WatchFactory>,
    pub db: Db,
    pub obsidian_transport: Rc<dyn ObsidianTransport>,
    /// `new SkillManager()`.
    pub create_skill_manager: Rc<dyn Fn() -> SkillManager>,
    /// What the voice transcription reaches by import.
    pub audio: sb_speech::core::incoming_audio_transcription::AudioServices,
    /// `process.exit`.
    pub exit: Rc<dyn Fn(i32)>,
}

impl BootHost {
    /// `process.env` as it stands now: once the skills are loaded, with what they set.
    pub fn process_env(&self) -> Env {
        (self.machine)().env
    }
}
