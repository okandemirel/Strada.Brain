//! The cases of `bootstrap-project-vault.test.ts` and `bootstrap-learning-seeds.test.ts`: the
//! boot's own provider and vault ranges over an invented project, and what they leave in the
//! vault registry and in `learning.db`. A child of this test binary runs each, with its own
//! environment; the provider is a local sink.

#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use sb_app::core::bootstrap::compose::host::BootHost;
use sb_app::core::bootstrap::compose::intelligence::compose_run_dependencies;
use sb_app::core::bootstrap::compose::product::{HostOptions, product_host};
use sb_app::core::bootstrap::compose::providers::{ProvidersPhase, compose_providers};
use sb_app::core::bootstrap::compose::tools::{compose_tools, load_skills};
use sb_app::core::bootstrap::compose::vaults::{VaultsPhase, compose_vaults};
use sb_app::core::bootstrap_stages::bootstrap_stages_types::RuntimeIntelligenceStageDeps;
use sb_app::core::bootstrap_stages::stage_finalization::{
    RuntimeIntelligenceParams, initialize_runtime_intelligence_stage,
};
use sb_app::core::bootstrap_stages::stage_runtime::runtime_state::{
    SessionMemory, SessionRuntimeParams, initialize_session_runtime_stage,
};
use sb_app::core::bootstrap_wiring::BootstrapDisposables;
use sb_app::core::shutdown_handlers::system::SystemProcess;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::skills::types::SkillConfig;
use sb_contracts::traits::VaultDirectory;
use sb_contracts::vault::vault_interface::{IVault, VaultKind};
use sb_contracts::vault::vault_registry::VaultInitStatus;
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::error::SkillError;
use sb_extensions::skills::World;
use sb_extensions::skills::skill_gating::GateResult;
use sb_extensions::skills::skill_loader::DiscoveredSkill;
use sb_extensions::skills::skill_manager::{SkillCollaborators, SkillManager};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::seeds::strada_core_seeds::STRADA_SEEDS;
use sb_learning::learning::seeds::strada_mcp_seeds::STRADA_MCP_SEEDS;
use sb_learning::learning::seeds::strada_modules_seeds::STRADA_MODULES_SEEDS;
use sb_net::net::{Client, Fetch, RequestInit, Response, Thrown};
use sb_replay::TempDir;
use sb_retrieval::rag::embeddings::embedding_cache::CachedEmbeddingProvider;
use sb_retrieval::rag::embeddings::hash_embeddings::HashEmbeddingProvider;
use sb_rt::{Task, sleep};

const CHILD: &str = "SB_BOOT2_VAULT_CASE";
const SINK: &str = "SB_BOOT2_SINK";
const ROOT: &str = "SB_BOOT2_ROOT";

/// `fetch` of the recording: every host is the sink.
struct SinkFetch {
    client: Client,
    origin: String,
}

impl Fetch for SinkFetch {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let path = url
            .split_once("://")
            .and_then(|(_, rest)| rest.find('/').map(|at| rest[at..].to_owned()))
            .unwrap_or_else(|| "/".to_owned());
        self.client.fetch(&format!("{}{path}", self.origin), init)
    }
}

// ── the child ───────────────────────────────────────────────────────────────

struct Dirs {
    /// The working folder of the child, above everything else.
    root: String,
    project: String,
    install: String,
}

impl Dirs {
    fn of(root: &str, case: &str) -> Self {
        let project = format!("{root}/Game");
        // Pointing this system at its own checkout: the project is the install root.
        let install = if case == "self_rooted_at_the_project" {
            project.clone()
        } else {
            format!("{root}/brain")
        };
        Self {
            root: root.to_owned(),
            project,
            install,
        }
    }
}

fn host(dirs: &Dirs) -> BootHost {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let repository = repository.to_str().unwrap();
    let env = sb_log::runtime_paths::process_env();
    let mut host = product_host(HostOptions {
        process: Rc::new(SystemProcess::new(env.clone())),
        env,
        module_dir: format!("{repository}/src/core"),
        nodehost_script: format!("{repository}/rust/crates/sb-nodehost/nodehost/host.mjs"),
        install_root: dirs.install.clone(),
        cwd: dirs.root.clone(),
        http: Rc::new(SinkFetch {
            client: Client::global(),
            origin: std::env::var(SINK).unwrap(),
        }),
    })
    .unwrap();
    host.tool_host.dotnet_available = Rc::new(|| false);
    host
}

/// The boot up to the end of the provider range.
async fn providers(
    dirs: &Dirs,
    set: impl FnOnce(&mut sb_config::config::config_types::Config),
) -> (ProvidersPhase, Rc<BootHost>, Rc<BootstrapDisposables>) {
    let env = sb_log::runtime_paths::process_env();
    let mut config = (*sb_config::config::config::load_config(Some(&env)).unwrap()).clone();
    set(&mut config);
    let logger =
        sb_log::logger::create_logger(config.log_level.as_str(), &config.log_file).unwrap();
    let host = Rc::new(host(dirs));
    let disposables = Rc::new(BootstrapDisposables::new());
    let phase = compose_providers(
        "cli".to_owned(),
        Rc::new(config),
        host.clone(),
        disposables.clone(),
        logger,
    )
    .await
    .unwrap();
    (phase, host, disposables)
}

/// The answer of a future, and how many turns it gave up before it was there.
async fn counting_turns<T>(future: impl Future<Output = T>) -> (T, u32) {
    let turns = Rc::new(std::cell::Cell::new(0_u32));
    let over = Rc::new(std::cell::Cell::new(false));
    let (counted, ended) = (turns.clone(), over.clone());
    drop(sb_rt::start(async move {
        while !ended.get() {
            sb_rt::yield_now().await;
            counted.set(counted.get() + 1);
        }
    }));
    let answer = future.await;
    over.set(true);
    (answer, turns.get())
}

/// A skill manager's collaborators with nothing to find, each answering at once.
struct NoSkills;

fn answered<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

impl SkillCollaborators for NoSkills {
    fn read_config(&self) -> Task<SkillConfig> {
        answered(SkillConfig::default())
    }

    fn discover(&self, _: Option<String>, _: Option<Vec<String>>) -> Task<Vec<DiscoveredSkill>> {
        answered(Vec::new())
    }

    fn check_gates(
        &self,
        _: Option<Value>,
        _: Option<Object>,
    ) -> Task<Result<GateResult, SkillError>> {
        unreachable!("no skill to gate")
    }

    fn load_tools(&self, _: DiscoveredSkill) -> Task<Result<Vec<Rc<dyn ITool>>, SkillError>> {
        unreachable!("no skill to load")
    }
}

/// The boot through its vault range, where the dashboard is handed the registry.
async fn vaults(dirs: &Dirs, enabled: bool, self_enabled: bool) -> VaultsPhase {
    let (phase, host, disposables) = providers(dirs, |config| {
        config.vault.enabled = enabled;
        config.vault.self_vault.enabled = self_enabled;
    })
    .await;
    let logger = sb_log::logger::get_logger().unwrap();
    compose_vaults(&phase, &host, &disposables, logger).await
}

fn ids(registered: &[Rc<dyn IVault>]) -> Vec<String> {
    registered
        .iter()
        .map(|vault| vault.id().as_str().to_owned())
        .collect()
}

fn owner(phase: &VaultsPhase, path: &str) -> (VaultKind, String) {
    let owner = phase.vault_registry.vault_for_path(path, None).unwrap();
    (owner.kind(), owner.root_path())
}

async fn case(case: &str, dirs: &Dirs) {
    match case {
        "default_config" => {
            let phase = vaults(dirs, false, true).await;
            let registered = phase.vault_registry.registered();
            let own = registered
                .iter()
                .find(|vault| vault.id().as_str() == "self:strada-brain")
                .unwrap();
            assert_eq!(own.kind(), VaultKind::Self_);
            // The self vault indexes the install root, not the working folder.
            assert_eq!(own.root_path(), dirs.install);
            assert_ne!(own.root_path(), dirs.root);
            assert_eq!(
                owner(&phase, &dirs.project),
                (VaultKind::UnityProject, dirs.project.clone())
            );
        }
        "not_scaffolded_yet" => {
            let phase = vaults(dirs, true, true).await;
            assert_eq!(
                owner(&phase, &dirs.project),
                (VaultKind::UnityProject, dirs.project.clone())
            );
        }
        "discovered_unity_project" => {
            let phase = vaults(dirs, true, true).await;
            let projects: Vec<Rc<dyn IVault>> = phase
                .vault_registry
                .registered()
                .into_iter()
                .filter(|vault| vault.kind() == VaultKind::UnityProject)
                .collect();
            assert_eq!(projects.len(), 1, "{:?}", ids(&projects));
            assert!(
                ids(&projects)[0].starts_with("unity:"),
                "{:?}",
                ids(&projects)
            );
            assert_eq!(owner(&phase, &dirs.project).1, dirs.project);
        }
        "self_rooted_at_the_project" => {
            let phase = vaults(dirs, false, true).await;
            assert_eq!(owner(&phase, &dirs.project).0, VaultKind::Self_);
            let all = ids(&phase.vault_registry.registered());
            assert!(!all.iter().any(|id| id.starts_with("generic:")), "{all:?}");
        }
        "init_tracked" => {
            let phase = vaults(dirs, false, false).await;
            let all = ids(&phase.vault_registry.registered());
            let generic = all.iter().filter(|id| id.starts_with("generic:")).count();
            assert!(generic >= 2, "{all:?}");
            assert!(all.iter().any(|id| id.starts_with("knowledge:")), "{all:?}");
            let untracked: Vec<&String> = all
                .iter()
                .filter(|id| {
                    !matches!(
                        VaultDirectory::get_init_state(&phase.vault_registry, (*id).clone())
                            .unwrap()
                            .map(|state| state.status),
                        Some(VaultInitStatus::Indexing | VaultInitStatus::Ready)
                    )
                })
                .collect();
            assert!(untracked.is_empty(), "{untracked:?}");
        }
        "turns" => {
            let (mut phase, host, disposables) = providers(dirs, |config| {
                config.vault.enabled = false;
                config.vault.self_vault.enabled = false;
                config.unity_project_path = String::new();
            })
            .await;
            // With a provider at hand the range opens no hash fallback, whose own file reads
            // take turns of their own.
            phase.cached_embedding_provider = Some(Rc::new(CachedEmbeddingProvider::new(
                Rc::new(HashEmbeddingProvider::new(Default::default())),
                Default::default(),
            )));
            let logger = sb_log::logger::get_logger().unwrap();
            let (_, turns) =
                counting_turns(compose_vaults(&phase, &host, &disposables, logger)).await;
            // The awaits of `bootstrap.ts` on this path: the imports and calls at lines 937,
            // 1009, 1053, 1060, 1061, 1073, 1074, 1096, 1148, 1149, 1155 and 1166.
            assert_eq!(turns, 12);
        }
        "stage_turns" => {
            let (phase, host, disposables) = providers(dirs, |config| {
                config.vault.enabled = false;
                config.vault.self_vault.enabled = false;
                config.model_intelligence.enabled = false;
                config.unity_project_path = String::new();
            })
            .await;
            let logger = sb_log::logger::get_logger().unwrap();
            let vaults = compose_vaults(&phase, &host, &disposables, logger).await;
            let tools = compose_tools(
                &phase,
                &vaults,
                &host,
                &disposables,
                Rc::new(|| Ok(None)),
                logger,
            )
            .await
            .unwrap();
            // The two stage calls of the range, each on its own.
            let session_deps = Default::default();
            let session = initialize_session_runtime_stage(
                SessionRuntimeParams {
                    config: phase.config.clone(),
                    logger,
                    memory_manager: phase
                        .memory
                        .clone()
                        .map(|memory| memory as Rc<dyn SessionMemory>),
                    providers: phase.provider_init.manager.clone(),
                    env: (*host.env).clone(),
                    module_dir: host.module_dir.clone(),
                },
                &session_deps,
            );
            let (session, of_session) = counting_turns(session).await;
            assert!(session.is_ok());
            let deps = RuntimeIntelligenceStageDeps::default();
            let intelligence = initialize_runtime_intelligence_stage(
                RuntimeIntelligenceParams {
                    config: phase.config.clone(),
                    logger,
                    provider_manager: phase.provider_init.manager.clone(),
                    learning_storage: phase.learning.storage.clone(),
                    db: host.db.clone(),
                    provider_health: host.provider_health.clone(),
                },
                &deps,
            );
            let (_, of_intelligence) = counting_turns(intelligence).await;
            let (run, of_range) = counting_turns(compose_run_dependencies(
                &phase,
                &tools,
                &host,
                &disposables,
                Default::default(),
                logger,
            ))
            .await;
            assert!(run.is_ok());
            // `bootstrap.ts` 1411 and 1425 await an async function each: the end of each is
            // heard one turn after it.
            assert_eq!(of_range, of_session + of_intelligence + 2);
        }
        "skill_turns" => {
            let (phase, mut host, _) = providers(dirs, |config| {
                config.vault.enabled = false;
                config.vault.self_vault.enabled = false;
                config.unity_project_path = String::new();
            })
            .await;
            // The manager's own file reads end with the loop's I/O, which a loop of yields
            // holds back: collaborators that have their answer at once stand in.
            let env = ProcessEnv::from_entries(Vec::new());
            let world = World {
                host: EnvHost::system(env.clone()),
                env,
                db: host.db.clone(),
            };
            Rc::get_mut(&mut host).unwrap().create_skill_manager =
                Rc::new(move || SkillManager::with_collaborators(world.clone(), Rc::new(NoSkills)));
            let logger = sb_log::logger::get_logger().unwrap();
            let alone = (host.create_skill_manager)();
            let (loaded, of_load) =
                counting_turns(async { alone.load_all(Some(String::new()), None).await }).await;
            assert!(loaded.is_ok());
            let (_, of_skills) = counting_turns(load_skills(&phase, &host, logger)).await;
            // `bootstrap.ts` 1313 and 1355: the import of the manager and `loadAll`.
            assert_eq!(of_skills, of_load + 1);
        }
        "learning_seeds" => {
            let (phase, ..) = providers(dirs, |_| {}).await;
            // Premise: the boot found both optional packages.
            assert!(phase.strada_deps.modules_installed);
            assert!(phase.strada_deps.mcp_installed);
            assert!(phase.learning.pipeline.is_some());
            let storage = phase.learning.storage.as_ref().unwrap();
            let seeded = |pattern: &str| {
                storage
                    .get_instinct_by_pattern(&JsString::from(pattern), Some("global"))
                    .unwrap()
                    .is_some()
            };
            // Core is seeded on every boot, so its rows prove the seeding pass ran.
            let wanted: Vec<&str> = STRADA_SEEDS
                .iter()
                .rev()
                .take(1)
                .chain(STRADA_MODULES_SEEDS)
                .chain(STRADA_MCP_SEEDS)
                .map(|seed| seed.pattern)
                .collect();
            for _ in 0..3000 {
                if wanted.iter().all(|pattern| seeded(pattern)) {
                    break;
                }
                sleep(20.0).await;
            }
            for pattern in wanted {
                assert!(seeded(pattern), "{pattern}");
            }
        }
        other => panic!("{other}"),
    }
}

#[test]
fn the_vault_child() {
    let Ok(name) = std::env::var(CHILD) else {
        return;
    };
    let root = std::env::var(ROOT).unwrap();
    sb_rt::run(async move {
        let dirs = Dirs::of(&root, &name);
        case(&name, &dirs).await;
        std::fs::write(format!("{root}/done"), "").unwrap();
        // The vaults index and watch for as long as the process lives.
        std::process::exit(0);
    })
    .unwrap();
}

// ── the parent ──────────────────────────────────────────────────────────────

/// Answers as the recording's `fetch` does, and keeps what was asked.
fn sink() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let kept = calls.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let kept = kept.clone();
            std::thread::spawn(move || answer(stream, &kept));
        }
    });
    (origin, calls)
}

fn answer(mut stream: TcpStream, calls: &Mutex<Vec<String>>) {
    let mut held = Vec::new();
    let mut chunk = [0_u8; 65536];
    loop {
        let Some(end) = held.windows(4).position(|w| w == b"\r\n\r\n") else {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(n) => held.extend_from_slice(&chunk[..n]),
            }
            continue;
        };
        let head = String::from_utf8_lossy(&held[..end]).into_owned();
        let length: usize = head
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.trim().parse().ok())
            .unwrap_or(0);
        while held.len() < end + 4 + length {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(n) => held.extend_from_slice(&chunk[..n]),
            }
        }
        held.drain(..end + 4 + length);
        let mut request = head.split_whitespace();
        let (method, target) = (request.next().unwrap(), request.next().unwrap());
        let path = target.split('?').next().unwrap();
        calls.lock().unwrap().push(format!("{method} {path}"));
        let message = r#"{"role":"assistant","content":"Recorded reply."}"#;
        let body = if path.contains("chat") {
            format!(
                r#"{{"id":"c1","object":"chat.completion","model":"invented-model","choices":[{{"index":0,"message":{message},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":10,"completion_tokens":3,"total_tokens":13}},"message":{message},"done":true}}"#
            )
        } else {
            r#"{"models":[{"name":"invented-model"}],"data":[{"id":"invented-model"}]}"#.to_owned()
        };
        let written = stream.write_all(
            format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        );
        if written.is_err() {
            return;
        }
    }
}

/// One boot at a time: a debug build's boot is heavy.
static ONE_BOOT: Mutex<()> = Mutex::new(());

fn put(path: &str, content: &str) {
    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// Runs `case` in a child over a new folder; `project` makes what the case's project holds.
fn child(case: &str, project: impl FnOnce(&Dirs)) {
    let _one = ONE_BOOT.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = TempDir::new().unwrap();
    // The registry compares real paths, and macOS's temporary folder is behind a link.
    let root = PathBuf::from(folder.path()).canonicalize().unwrap();
    let root = root.to_str().unwrap().to_owned();
    let at = |part: &str| format!("{root}/{part}");
    let dirs = Dirs::of(&root, case);
    std::fs::create_dir_all(&dirs.project).unwrap();
    project(&dirs);
    put(
        &format!("{}/.git/HEAD", dirs.install),
        "ref: refs/heads/main\n",
    );
    put(
        &format!("{}/package.json", dirs.install),
        "{\"name\":\"strada-brain\",\"version\":\"1.0.0\"}\n",
    );
    // The framework sync's clone is answered by an invented package, not by the network.
    let git = include_str!("../../../fixtures/sb-app/W10-BOOT2/fake-git.sh");
    for name in ["claude", "codex", "gh", "npm", "dotnet", "git"] {
        let fake = at(&format!("fakes/{name}"));
        put(
            &fake,
            if name == "git" {
                git
            } else {
                "#!/bin/sh\nexit 1\n"
            },
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let path = std::env::join_paths(std::iter::once(PathBuf::from(at("fakes"))).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();
    let (origin, _calls) = sink();
    let ran = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_vault_child", "--nocapture"])
        .current_dir(&root)
        .env_clear()
        .env("PATH", path)
        .env(CHILD, case)
        .env(SINK, &origin)
        .env(ROOT, &root)
        .env("HOME", &root)
        .env("USERPROFILE", &root)
        .env("STRADA_HOME", at(".strada"))
        .env("TMPDIR", &root)
        .env("TZ", "UTC")
        .env("LANG", "en_US.UTF-8")
        .env("UNITY_PROJECT_PATH", &dirs.project)
        .env("PROVIDER_CHAIN", "ollama")
        .env("OLLAMA_BASE_URL", "http://127.0.0.1:11434")
        .env("OLLAMA_MODEL", "invented-model")
        .env("EMBEDDING_PROVIDER", "ollama")
        .env("RAG_ENABLED", "false")
        .env("DASHBOARD_ENABLED", "false")
        .env("LOG_LEVEL", "error")
        .env("LOG_FILE", at("boot.log"))
        .env("MEMORY_DB_PATH", at("memory"))
        .output()
        .unwrap();
    assert!(
        ran.status.success() && Path::new(&at("done")).exists(),
        "{}{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    );
}

#[test]
fn indexes_the_project_with_the_default_vault_config_though_the_self_vault_registered_first() {
    child("default_config", |_| {});
}

#[test]
fn the_vault_range_gives_up_one_turn_for_each_await_of_the_original() {
    child("turns", |_| {});
}

#[test]
fn the_session_and_intelligence_stages_are_each_awaited() {
    child("stage_turns", |_| {});
}

#[test]
fn the_skill_load_gives_up_one_turn_for_each_await_of_the_original() {
    child("skill_turns", |_| {});
}

#[test]
fn indexes_a_project_unity_discovery_rejected() {
    child("not_scaffolded_yet", |_| {});
}

#[test]
fn adds_no_second_vault_over_a_project_unity_discovery_already_indexed() {
    child("discovered_unity_project", |dirs| {
        let project = &dirs.project;
        std::fs::create_dir_all(format!("{project}/Assets")).unwrap();
        put(
            &format!("{project}/ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.0f1\n",
        );
        put(&format!("{project}/Packages/manifest.json"), "{}\n");
    });
}

#[test]
fn adds_no_second_whole_tree_vault_when_the_self_vault_is_rooted_at_the_project() {
    child("self_rooted_at_the_project", |_| {});
}

#[test]
fn tracks_the_init_of_every_vault_it_indexes_in_the_background() {
    child("init_tracked", |_| {});
}

#[test]
fn modules_and_mcp_seeds_land_in_learning_db_when_the_project_has_those_packages() {
    child("learning_seeds", |dirs| {
        put(
            &format!("{}/Packages/com.strada.modules/package.json", dirs.project),
            "{\"name\":\"com.strada.modules\",\"version\":\"1.0.0\"}\n",
        );
        put(&format!("{}/Packages/manifest.json", dirs.project), "{}\n");
        put(
            &format!("{}/Strada.MCP/package.json", dirs.root),
            "{\"name\":\"strada-mcp\",\"version\":\"1.0.0\"}\n",
        );
    });
}
