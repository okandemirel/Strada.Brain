//! The collaborators of a registry under test.

#![allow(dead_code, clippy::unwrap_used, clippy::unimplemented)]

pub mod memory;
pub mod rag;
pub mod strada_mcp;
pub mod values;

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use sb_browser::agents::tools::browser_automation::{Browser, BrowserToolDeps, BrowserType, Reply};
use sb_config::config::config::load_config;
use sb_config::config::config_types::Config;
use sb_config::config::strada_deps::DepsHost;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolMetadata as IntrinsicMetadata,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_extensions::env::ProcessEnv;
use sb_extensions::skills::World;
use sb_js::json::Object;
use sb_log::runtime_paths::{Env, Platform};
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_net::utils::media_processor::MediaNet;
use sb_nodehost::helper::{Helper, HelperPlugins, HelperSpec, HelperStradaModules};
use sb_rt::Task;
use sb_security::security::browser_security::{
    DispatchAgent, FetchRequest, FetchResponse, PinnedLookup, PinnedTransport,
};
use sb_speech::agents::tools::speech_to_text::SpeechNet;
use sb_sqlite::Db;
use sb_toolset::core::tool_registry::{ToolHost, ToolRegistry, strada_mcp_load};

/// A folder of its own under the system's, links resolved.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(label: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "sb-toolset-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(sb_log::node_fs::canonicalize(path).unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn at(&self, relative: &str) -> String {
        self.0.join(relative).to_str().unwrap().to_owned()
    }

    pub fn write(&self, relative: &str, content: &str) -> String {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        self.at(relative)
    }

    pub fn dir(&self, relative: &str) -> String {
        fs::create_dir_all(self.0.join(relative)).unwrap();
        self.at(relative)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct NoBrowser;

impl BrowserType for NoBrowser {
    fn launch(&self, _: bool) -> Reply<Rc<dyn Browser>> {
        unimplemented!("no browser in these tests")
    }
}

struct NoNetwork;

impl PinnedTransport for NoNetwork {
    fn agent(&self, _: PinnedLookup) -> Rc<dyn DispatchAgent> {
        unimplemented!("no network in these tests")
    }

    fn fetch(&self, _: &str, _: FetchRequest) -> Task<Result<FetchResponse, AppError>> {
        unimplemented!("no network in these tests")
    }
}

impl Fetch for NoNetwork {
    fn fetch(&self, _: &str, _: RequestInit) -> Task<Result<Response, Thrown>> {
        unimplemented!("no network in these tests")
    }
}

pub fn browser_deps() -> BrowserToolDeps {
    BrowserToolDeps {
        chromium: Rc::new(NoBrowser),
        transport: Rc::new(NoNetwork),
        resolver: None,
    }
}

pub fn speech_net() -> SpeechNet {
    SpeechNet {
        fetch: Rc::new(NoNetwork),
        media: MediaNet {
            transport: Rc::new(NoNetwork),
            resolver: None,
        },
    }
}

pub fn helper() -> Helper {
    Helper::new(HelperSpec {
        node: "node".to_owned(),
        script: format!(
            "{}/../sb-nodehost/nodehost/host.mjs",
            env!("CARGO_MANIFEST_DIR")
        ),
        cwd: None,
    })
}

/// The detection of Strada.MCP with nothing of this machine in reach.
pub fn deps_host(temp: &TempDir) -> DepsHost {
    let mut env = Env::new();
    env.insert("HOME".to_owned(), temp.dir("home"));
    env.insert("PATH".to_owned(), temp.dir("bin"));
    DepsHost {
        env,
        cwd: temp.dir("cwd"),
        install_root: temp.at("none/Strada.Brain"),
        platform: Platform::current(),
    }
}

/// What a test chooses of a host.
#[derive(Clone, Default)]
pub struct Choice {
    pub openai_api_key: Option<String>,
    pub dotnet: bool,
}

pub fn host(temp: &TempDir, helper: &Helper, choice: Choice) -> ToolHost {
    let db = Db::spawn().unwrap();
    ToolHost {
        plugins: Rc::new(HelperPlugins(helper.clone())),
        strada_mcp: strada_mcp_load(
            deps_host(temp),
            Rc::new(HelperStradaModules(helper.clone())),
        ),
        browser: Rc::new(|| Ok(browser_deps())),
        speech: Rc::new(|| Ok(speech_net())),
        create_skill: Rc::new(move || {
            World::system(ProcessEnv::from_entries(Vec::new()), db.clone())
        }),
        openai_api_key: Rc::new(move || choice.openai_api_key.clone()),
        dotnet_available: Rc::new(move || choice.dotnet),
    }
}

/// The configuration of the product, loaded from an environment of its own.
pub fn config(temp: &TempDir, project: &str) -> Config {
    let mut env = Env::new();
    env.insert("HOME".to_owned(), temp.dir("home"));
    env.insert("ANTHROPIC_API_KEY".to_owned(), "test".to_owned());
    env.insert("UNITY_PROJECT_PATH".to_owned(), project.to_owned());
    let mut config = (*load_config(Some(&env)).unwrap()).clone();
    config.shell_enabled = true;
    config.security.read_only_mode = false;
    config.unity_project_path = project.to_owned();
    config
}

/// A tool of the test's own.
pub struct Mock {
    pub name: String,
    pub description: String,
    pub schema: Object,
    pub metadata: Option<IntrinsicMetadata>,
    pub read_only_undeclared: bool,
    pub answer: String,
    /// Input, project path and working directory of each call.
    pub calls: Rc<RefCell<Vec<(Object, String, String)>>>,
}

impl Mock {
    pub fn new(name: &str) -> Self {
        let mut schema = Object::new();
        schema.insert("type", "object");
        schema.insert("properties", Object::new());
        Mock {
            name: name.to_owned(),
            description: format!("Mock {name}"),
            schema,
            metadata: None,
            read_only_undeclared: false,
            answer: format!("executed {name}"),
            calls: Rc::default(),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Mock {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        self.description.clone()
    }

    fn input_schema(&self) -> Object {
        self.schema.clone()
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.calls.borrow_mut().push((
            input,
            context.project_path.clone(),
            context.working_directory.clone(),
        ));
        Ok(ToolExecutionResult {
            content: self.answer.as_str().into(),
            is_error: None,
            metadata: None,
        })
    }
}

impl ITool for Mock {
    fn metadata(&self) -> Option<IntrinsicMetadata> {
        self.metadata.clone()
    }

    fn read_only_undeclared(&self) -> bool {
        self.read_only_undeclared
    }
}

/// `{ isReadOnly }` as a tool's own metadata.
pub fn declares(is_read_only: bool) -> IntrinsicMetadata {
    use sb_contracts::agents::tools::tool_core_interface::{ToolCategory, ToolRiskLevel};
    IntrinsicMetadata {
        name: String::new(),
        description: String::new(),
        category: ToolCategory::Custom,
        risk_level: ToolRiskLevel::Safe,
        is_read_only,
        requires_confirmation: false,
        examples: None,
        version: None,
        author: None,
        dependencies: None,
        tags: None,
    }
}

/// The process-wide logger, set up once in a folder that lives as long as the binary.
pub fn logger() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let path = std::env::temp_dir().join(format!("sb-toolset-log-{}", std::process::id()));
        sb_log::create_logger("error", path.to_str().unwrap()).unwrap();
    });
}

/// A folder, a helper and a registry that reaches nothing of this machine.
pub struct Rig {
    pub temp: TempDir,
    pub helper: Helper,
}

impl Rig {
    pub fn new(label: &str) -> Self {
        logger();
        Rig {
            temp: TempDir::new(label),
            helper: helper(),
        }
    }

    pub fn host(&self) -> ToolHost {
        host(&self.temp, &self.helper, Choice::default())
    }

    pub fn registry(&self) -> ToolRegistry {
        ToolRegistry::new(&[], self.host())
    }

    pub fn config(&self) -> Config {
        config(&self.temp, &self.temp.dir("project"))
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.helper.stop();
    }
}
