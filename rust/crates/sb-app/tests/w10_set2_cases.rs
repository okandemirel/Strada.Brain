//! W10-SET2: the cases of the original's three test files (see `ported-tests.txt`).

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_app::core::setup_wizard::{ListenError, SETUP_DEFAULT_ENV_KEYS};
use sb_app::core::terminal_wizard::{
    Commands, LaunchWebSetupWizardOptions, McpDeps, PortError, ProviderAuthMode, RagInput,
    SystemCommands, TERMINAL_WIZARD_DEFAULT_ENV_KEYS, TERMINAL_WIZARD_OWNED_ENV_KEYS,
    TerminalWizardDeps, WebWizard, WizardAnswers, code_root, comspec,
    find_available_setup_wizard_port, generate_env_content, get_channel_credential_fields,
    get_remaining_response_provider_choices, has_auto_embedding_candidate, launch_web_setup_wizard,
    project_local_mcp_awaiting_trust, resolve_rag_setup, sanitize_env_value,
    terminal_wizard_owned_env_keys_for, validate_channel_credentials, validate_unity_path,
};
use sb_channels::channels::cli::repl::{Readline, ReadlineEvents, Terminal};
use sb_config::config::strada_deps::DepsHost;
use sb_config::core::setup_env_persistence::{PersistSetupOptions, persist_setup};
use sb_log::runtime_paths::Env;
use sb_replay::TempDir;
use sb_rt::{Task, start, yield_now};

fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn answers(provider: &str, channel: &str) -> WizardAnswers {
    WizardAnswers {
        unity_project_path: "/Users/test/MyGame".to_owned(),
        provider: provider.to_owned(),
        channel: channel.to_owned(),
        language: "en".to_owned(),
        ..WizardAnswers::default()
    }
}

fn keyed(provider: &str, key: &str, embedding: Option<&str>, channel: &str) -> WizardAnswers {
    WizardAnswers {
        api_key: Some(key.to_owned()),
        embedding_provider: embedding.map(str::to_owned),
        ..answers(provider, channel)
    }
}

fn content(answers: &WizardAnswers) -> String {
    generate_env_content(answers).unwrap()
}

fn holds(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "no {part:?} in:\n{text}");
    }
}

fn parsed(text: &str) -> HashMap<String, String> {
    sb_config::dotenv::parse(text)
        .unwrap()
        .iter()
        .map(|(k, v)| (k.to_string_lossy(), v.as_str().unwrap().to_string_lossy()))
        .collect()
}

#[test]
fn uses_embedding_provider_for_gemini_and_aligns_dashboard_port_defaults() {
    let text = content(&keyed("gemini", "AIza-test-key", Some("gemini"), "web"));
    holds(&text, &["EMBEDDING_PROVIDER=gemini", "DASHBOARD_PORT=3100"]);
    assert!(!text.contains("RAG_EMBEDDING_PROVIDER=gemini"));
}

#[test]
fn supports_a_dedicated_embedding_provider_key_independent_from_the_response_chain() {
    let text = content(&WizardAnswers {
        embedding_api_key: Some("AIza-gemini-key".to_owned()),
        ..keyed(
            "openai",
            concat!("sk-proj-", "openai-key"),
            Some("gemini"),
            "web",
        )
    });
    holds(
        &text,
        &[
            concat!("OPENAI_API_KEY='sk-proj-", "openai-key'"),
            "PROVIDER_CHAIN=openai",
            "GEMINI_API_KEY='AIza-gemini-key'",
            "EMBEDDING_PROVIDER=gemini",
        ],
    );
}

#[test]
fn supports_openai_chatgpt_codex_subscription_mode_without_writing_an_openai_api_key() {
    let text = content(&WizardAnswers {
        openai_auth_mode: Some(ProviderAuthMode::ChatgptSubscription),
        embedding_provider: Some("openai".to_owned()),
        embedding_api_key: Some(concat!("sk-proj-", "openai-embed-key").to_owned()),
        ..answers("openai", "web")
    });
    holds(
        &text,
        &[
            "OPENAI_AUTH_MODE=chatgpt-subscription",
            "PROVIDER_CHAIN=openai",
            concat!("OPENAI_API_KEY='sk-proj-", "openai-embed-key'"),
        ],
    );
}

#[test]
fn supports_claude_subscription_mode_with_a_bearer_auth_token() {
    let text = content(&WizardAnswers {
        provider_auth_modes: HashMap::from([(
            "claude".to_owned(),
            ProviderAuthMode::ClaudeSubscription,
        )]),
        provider_chain: Some(strings(&["claude"])),
        provider_credentials: map(&[("claude", "claude-subscription-token-123456")]),
        embedding_provider: Some("auto".to_owned()),
        ..answers("claude", "web")
    });
    holds(
        &text,
        &[
            "ANTHROPIC_AUTH_MODE=claude-subscription",
            "ANTHROPIC_AUTH_TOKEN='claude-subscription-token-123456'",
            "PROVIDER_CHAIN=claude",
        ],
    );
    assert!(!text.contains("ANTHROPIC_API_KEY"));
}

#[test]
fn supports_other_response_providers_without_falling_back_to_claude_gemini_only_logic() {
    let text = content(&keyed("deepseek", "sk-deepseek-key", Some("auto"), "cli"));
    holds(
        &text,
        &[
            "DEEPSEEK_API_KEY='sk-deepseek-key'",
            "PROVIDER_CHAIN=deepseek",
        ],
    );
}

#[test]
fn supports_ollama_as_a_keyless_local_provider() {
    let text = content(&WizardAnswers {
        embedding_provider: Some("ollama".to_owned()),
        ..answers("ollama", "cli")
    });
    holds(
        &text,
        &["PROVIDER_CHAIN=ollama", "EMBEDDING_PROVIDER=ollama"],
    );
    assert!(!text.contains("OLLAMA_API_KEY"));
}

#[test]
fn supports_a_multi_provider_response_chain_with_independent_embedding_credentials() {
    let embed = concat!("sk-proj-", "openai-embed-key");
    let text = content(&WizardAnswers {
        provider_chain: Some(strings(&["openai", "gemini", "qwen"])),
        provider_credentials: map(&[
            ("gemini", "AIza-gemini-response-key"),
            ("qwen", "sk-qwen-key"),
        ]),
        provider_auth_modes: HashMap::from([(
            "openai".to_owned(),
            ProviderAuthMode::ChatgptSubscription,
        )]),
        embedding_provider: Some("openai".to_owned()),
        embedding_api_key: Some(embed.to_owned()),
        ..answers("openai", "web")
    });
    holds(
        &text,
        &[
            "PROVIDER_CHAIN=openai,gemini,qwen",
            "OPENAI_AUTH_MODE=chatgpt-subscription",
            "GEMINI_API_KEY='AIza-gemini-response-key'",
            "QWEN_API_KEY='sk-qwen-key'",
            &format!("OPENAI_API_KEY='{embed}'"),
        ],
    );
}

fn port_search(
    preferred: f64,
    attempts: u32,
    free: impl Fn(f64) -> bool + 'static,
) -> Result<f64, String> {
    sb_rt::run(async move {
        let can_use = move |port: f64| {
            let task: Task<Result<bool, PortError>> = Task::pending();
            task.settle(Ok(free(port)));
            task
        };
        find_available_setup_wizard_port(preferred, attempts, Some(&can_use), None)
            .await
            .map_err(|e| e.to_string())
    })
    .unwrap()
}

#[test]
fn returns_the_preferred_port_when_it_is_free() {
    assert_eq!(port_search(4100.0, 1, |_| true), Ok(4100.0));
}

#[test]
fn falls_forward_when_the_preferred_port_is_already_in_use() {
    let free = |p: f64| p != 4100.0 && p != 4101.0;
    assert_eq!(port_search(4100.0, 5, free), Ok(4102.0));
}

#[test]
fn falls_back_to_a_secondary_port_list_when_the_preferred_range_is_exhausted() {
    assert_eq!(port_search(4100.0, 2, |p| p == 5050.0), Ok(5050.0));
}

#[test]
fn returns_only_providers_that_are_not_already_in_the_response_chain() {
    let left = get_remaining_response_provider_choices(&strings(&["claude", "gemini"]));
    assert!(!left.contains(&"claude") && !left.contains(&"gemini"));
    assert!(left.contains(&"openai") && left.contains(&"kimi"));
}

#[test]
fn uses_strada_install_root_rather_than_the_process_working_directory() {
    let root = code_root(Some("/Users/test/Strada.Brain"), "/elsewhere/dist/core");
    assert_eq!(root, "/Users/test/Strada.Brain");
}

#[test]
fn falls_back_to_the_module_s_own_root_when_nothing_is_configured_guard() {
    let own = sb_js::path::resolve(&["/opt/strada"], || {
        std::env::current_dir()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    });
    assert_eq!(code_root(None, "/opt/strada/dist/core"), own);
    assert_eq!(code_root(Some("  "), "/opt/strada/src/core"), own);
}

/// A console that keeps what it is told and opens no terminal.
#[derive(Default)]
struct Console(RefCell<Vec<String>>);

struct NoInput;

impl Readline for NoInput {
    fn close(&self) {}
    fn prompt(&self) {}
    fn set_prompt(&self, _: &str) {}
}

impl Terminal for Console {
    fn log(&self, text: &str) {
        self.0.borrow_mut().push(text.to_owned());
    }
    fn error(&self, text: &str) {
        self.log(text);
    }
    fn write(&self, text: &str) {
        self.log(text);
    }
    fn create_interface(&self, _: ReadlineEvents) -> Rc<dyn Readline> {
        Rc::new(NoInput)
    }
}

#[derive(Clone)]
struct FakeWizard {
    listened: Rc<Cell<u32>>,
    waited: Rc<Cell<u32>>,
    completion: Task<()>,
}

impl FakeWizard {
    fn new() -> Self {
        Self {
            listened: Rc::default(),
            waited: Rc::default(),
            completion: Task::pending(),
        }
    }
}

impl WebWizard for FakeWizard {
    fn listen(&self) -> Task<Result<(), ListenError>> {
        self.listened.set(self.listened.get() + 1);
        done(Ok(()))
    }

    fn wait_for_completion(&self) -> Task<()> {
        self.waited.set(self.waited.get() + 1);
        self.completion.clone()
    }
}

fn done<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

struct Launch {
    options: LaunchWebSetupWizardOptions<FakeWizard>,
    console: Rc<Console>,
    waited_for: Rc<RefCell<Vec<String>>>,
    opened: Rc<RefCell<Vec<String>>>,
    created: Rc<RefCell<Vec<f64>>>,
}

fn launch(port: f64, wizard: &FakeWizard) -> Launch {
    let console = Rc::new(Console::default());
    let mut deps = TerminalWizardDeps::process(Env::new(), "/opt/strada/src/core".to_owned());
    deps.terminal = console.clone();
    let waited_for: Rc<RefCell<Vec<String>>> = Rc::default();
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    let created: Rc<RefCell<Vec<f64>>> = Rc::default();
    let (waiting, opening, creating) = (waited_for.clone(), opened.clone(), created.clone());
    let wizard = wizard.clone();
    let options = LaunchWebSetupWizardOptions {
        requested_port: Some(4100.0),
        find_port: Rc::new(move |_| done(Ok(port))),
        create_wizard: Rc::new(move |port| {
            creating.borrow_mut().push(port);
            done(wizard.clone())
        }),
        wait_for_url_ready: Rc::new(move |url| {
            waiting.borrow_mut().push(url);
            done(())
        }),
        open_browser: Rc::new(move |url| opening.borrow_mut().push(url.to_owned())),
        deps,
    };
    Launch {
        options,
        console,
        waited_for,
        opened,
        created,
    }
}

#[test]
fn waits_for_setup_completion_before_returning_the_wizard() {
    sb_rt::run(async {
        let wizard = FakeWizard::new();
        let l = launch(4100.0, &wizard);
        let settled = Rc::new(Cell::new(false));
        let (flag, options) = (settled.clone(), l.options);
        let made = wizard.listened.clone();
        let launching = start(async move {
            let result = launch_web_setup_wizard(options).await;
            flag.set(true);
            result
                .map(|back| Rc::ptr_eq(&back.listened, &made))
                .map_err(|e| e.to_string())
        });
        for _ in 0..20 {
            yield_now().await;
        }
        assert!(!settled.get());
        wizard.completion.settle(());
        assert_eq!(launching.await, Ok(true));
        assert_eq!((wizard.listened.get(), wizard.waited.get()), (1, 1));
        for urls in [&l.waited_for, &l.opened] {
            assert!(urls.borrow()[0].contains("http://127.0.0.1:4100/?strada-setup=1&t="));
        }
    })
    .unwrap();
}

#[test]
fn reuses_the_same_handoff_flow_when_setup_falls_to_another_port() {
    sb_rt::run(async {
        let wizard = FakeWizard::new();
        wizard.completion.settle(());
        let l = launch(4102.0, &wizard);
        let back = launch_web_setup_wizard(l.options).await.ok().unwrap();
        assert!(Rc::ptr_eq(&back.listened, &wizard.listened));
        assert_eq!(*l.created.borrow(), [4102.0]);
        assert!(l.waited_for.borrow()[0].contains("http://127.0.0.1:4102/?strada-setup=1&t="));
        let printed = l.console.0.borrow().join("\n");
        holds(
            &printed,
            &["Port 4100 is already in use. Starting the setup wizard on http://127.0.0.1:4102/"],
        );
    })
    .unwrap();
}

#[test]
fn names_what_each_channel_must_carry_and_refuses_a_channel_that_carries_none() {
    assert!(get_channel_credential_fields("web").is_empty());
    assert!(get_channel_credential_fields("cli").is_empty());
    assert!(get_channel_credential_fields("nope").is_empty());
    let telegram: Vec<_> = get_channel_credential_fields("telegram")
        .iter()
        .map(|f| f.env_key)
        .collect();
    assert_eq!(
        telegram,
        ["TELEGRAM_BOT_TOKEN", "ALLOWED_TELEGRAM_USER_IDS"]
    );

    assert!(validate_channel_credentials("web", &HashMap::new()).valid);
    let missing = validate_channel_credentials("telegram", &HashMap::new());
    assert!(!missing.valid);
    holds(
        &missing.error.unwrap(),
        &["TELEGRAM_BOT_TOKEN", "Nothing was written"],
    );
    let blank = map(&[
        ("TELEGRAM_BOT_TOKEN", "   "),
        ("ALLOWED_TELEGRAM_USER_IDS", "1"),
    ]);
    assert!(!validate_channel_credentials("telegram", &blank).valid);
    let given = map(&[
        ("TELEGRAM_BOT_TOKEN", "123:ABC"),
        ("ALLOWED_TELEGRAM_USER_IDS", "1"),
    ]);
    let ok = validate_channel_credentials("telegram", &given);
    assert!(ok.valid && ok.error.is_none());
}

#[test]
fn writes_the_channel_s_credentials_it_was_given_and_opencode_s_base_url() {
    let text = content(&WizardAnswers {
        provider_chain: Some(strings(&["opencode"])),
        provider_credentials: map(&[("opencode", "sk-oc-123456789")]),
        embedding_provider: Some("ollama".to_owned()),
        channel_credentials: map(&[
            ("TELEGRAM_BOT_TOKEN", "123:ABC"),
            ("ALLOWED_TELEGRAM_USER_IDS", "42"),
        ]),
        ..answers("", "telegram")
    });
    holds(
        &text,
        &[
            "DEFAULT_CHANNEL=telegram",
            "TELEGRAM_BOT_TOKEN='123:ABC'",
            "ALLOWED_TELEGRAM_USER_IDS='42'",
            "OPENCODE_BASE_URL=",
        ],
    );
}

#[test]
fn writes_values_dotenv_reads_back_unchanged_windows_paths_quotes_cor_1() {
    let text = content(&WizardAnswers {
        unity_project_path: "C:\\repos\\Game".to_owned(),
        provider_chain: Some(strings(&["claude", "gemini"])),
        provider_credentials: map(&[("claude", "sk-ant-a\"b"), ("gemini", "AIza'x#y")]),
        channel_credentials: map(&[
            ("TELEGRAM_BOT_TOKEN", "123:A#B"),
            ("ALLOWED_TELEGRAM_USER_IDS", "42"),
        ]),
        ..answers("", "telegram")
    });
    let read = parsed(&text);
    assert_eq!(read["UNITY_PROJECT_PATH"], "C:\\repos\\Game");
    assert_eq!(read["ANTHROPIC_API_KEY"], "sk-ant-a\"b");
    assert_eq!(read["GEMINI_API_KEY"], "AIza'x#y");
    assert_eq!(read["TELEGRAM_BOT_TOKEN"], "123:A#B");
}

fn rag(chain: &[&str], credentials: &[(&str, &str)], embedding: Option<&str>) -> RagInput {
    RagInput {
        provider_chain: strings(chain),
        provider_credentials: map(credentials),
        embedding_provider: embedding.map(str::to_owned),
        embedding_api_key: None,
    }
}

#[test]
fn rag_follows_the_embedding_candidate_off_with_a_reason_when_nothing_can_embed() {
    let claude = [("claude", "sk-ant-1")];
    let alone = resolve_rag_setup(&rag(&["claude"], &claude, None));
    assert!(!alone.rag_enabled && alone.reason.is_some());
    assert!(!has_auto_embedding_candidate(
        &strings(&["claude"]),
        &map(&claude)
    ));
    assert!(has_auto_embedding_candidate(
        &strings(&["claude", "gemini"]),
        &map(&[("gemini", "key")])
    ));
    assert!(resolve_rag_setup(&rag(&["claude", "gemini"], &[("gemini", "key")], None)).rag_enabled);
    assert!(has_auto_embedding_candidate(
        &strings(&["ollama"]),
        &HashMap::new()
    ));
    assert!(resolve_rag_setup(&rag(&["ollama"], &[], None)).rag_enabled);
    let explicit = resolve_rag_setup(&rag(&["claude"], &[], Some("openai")));
    assert!(!explicit.rag_enabled);
    assert_eq!(explicit.embedding_provider, "auto");
}

#[test]
fn a_rag_less_chain_says_so_in_the_file_instead_of_leaving_rag_on() {
    let text = content(&WizardAnswers {
        provider_chain: Some(strings(&["claude"])),
        provider_credentials: map(&[("claude", "sk-ant-123456789")]),
        ..answers("", "web")
    });
    holds(
        &text,
        &[
            "RAG_ENABLED=false",
            "# RAG stays off until an embedding-capable provider is configured",
        ],
    );
}

fn persisted(
    existing: &str,
    lines: Vec<String>,
    owned: &[&str],
    defaults: &[&str],
) -> (HashMap<String, String>, Vec<String>) {
    let dir = TempDir::new().unwrap();
    let env_path = format!("{}/.env", dir.path());
    std::fs::write(&env_path, existing).unwrap();
    let options = PersistSetupOptions {
        owned_keys: strings(owned),
        default_keys: strings(defaults),
        ..PersistSetupOptions::default()
    };
    sb_rt::run(async move {
        let result = persist_setup(&env_path, &lines, &options).await.unwrap();
        let effective = result
            .effective
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v.as_str().unwrap().to_string_lossy()))
            .collect();
        (effective, result.merge.removed)
    })
    .unwrap()
}

#[test]
fn does_not_own_strada_budget_daily_usd_so_an_existing_limit_survives_a_re_run() {
    let owned = &*TERMINAL_WIZARD_OWNED_ENV_KEYS;
    assert!(!owned.contains(&"STRADA_BUDGET_DAILY_USD"));
    assert!(owned.contains(&"PROVIDER_CHAIN") && owned.contains(&"KIMI_API_KEY"));
    let (effective, _) = persisted(
        "STRADA_BUDGET_DAILY_USD=0\nKIMI_API_KEY=old\nDEEPSEEK_API_KEY=drop-me\n",
        strings(&["PROVIDER_CHAIN=\"kimi\"", "KIMI_API_KEY=\"sk-new\""]),
        owned,
        &SETUP_DEFAULT_ENV_KEYS,
    );
    assert_eq!(effective["STRADA_BUDGET_DAILY_USD"], "0");
    assert_eq!(effective["KIMI_API_KEY"], "sk-new");
    assert!(!effective.contains_key("DEEPSEEK_API_KEY"));
}

fn kimi() -> WizardAnswers {
    WizardAnswers {
        provider_chain: Some(strings(&["kimi"])),
        provider_credentials: map(&[("kimi", "sk-kimi-new")]),
        embedding_provider: Some("ollama".to_owned()),
        ..answers("", "web")
    }
}

#[test]
fn keeps_the_opt_outs_limits_preset_model_picks_and_port_it_never_asked_about() {
    let existing = [
        "STRADA_DAEMON_ENABLED=false",
        "STRADA_DAEMON_DAILY_BUDGET=2",
        "AUTO_UPDATE_ENABLED=false",
        "AUTONOMOUS_DEFAULT_ENABLED=true",
        "SYSTEM_PRESET=budget",
        "CLAUDE_MODEL=claude-sonnet-5",
        "EMBEDDING_PROVIDER=ollama",
        "EMBEDDING_MODEL=bge-m3",
        "WEB_CHANNEL_PORT=4000",
        "DEEPSEEK_API_KEY=deselected",
        "TELEGRAM_BOT_TOKEN=deselected",
        "",
    ]
    .join("\n");
    let text = content(&kimi());
    let owned = terminal_wizard_owned_env_keys_for(&parsed(&existing), &parsed(&text));
    let lines = text.split('\n').map(str::to_owned).collect();
    let (effective, mut removed) =
        persisted(&existing, lines, &owned, &TERMINAL_WIZARD_DEFAULT_ENV_KEYS);
    for line in existing
        .lines()
        .take(9)
        .filter(|l| !l.starts_with("EMBEDDING_PROVIDER"))
    {
        let (key, value) = line.split_once('=').unwrap();
        assert_eq!(effective[key], value, "{key}");
    }
    assert_eq!(effective["KIMI_API_KEY"], "sk-kimi-new");
    removed.sort();
    assert_eq!(removed, ["DEEPSEEK_API_KEY", "TELEGRAM_BOT_TOKEN"]);
}

#[test]
fn every_key_it_writes_is_one_it_owns_or_writes_only_when_absent_guard() {
    let text = content(&WizardAnswers {
        channel: "telegram".to_owned(),
        channel_credentials: map(&[
            ("TELEGRAM_BOT_TOKEN", "1:A"),
            ("ALLOWED_TELEGRAM_USER_IDS", "1"),
        ]),
        ..kimi()
    });
    let known: HashSet<&str> = TERMINAL_WIZARD_OWNED_ENV_KEYS
        .iter()
        .chain(TERMINAL_WIZARD_DEFAULT_ENV_KEYS.iter())
        .copied()
        .collect();
    for key in parsed(&text).keys() {
        assert!(known.contains(key.as_str()), "{key}");
    }
}

#[test]
fn drops_an_embedding_model_only_when_the_embedding_provider_changes() {
    let generated = parsed(&content(&WizardAnswers {
        provider_chain: Some(strings(&["gemini"])),
        provider_credentials: map(&[("gemini", "AIza-1")]),
        embedding_provider: Some("gemini".to_owned()),
        ..answers("", "web")
    }));
    let drops = |before: &str| {
        terminal_wizard_owned_env_keys_for(&map(&[("EMBEDDING_PROVIDER", before)]), &generated)
            .contains(&"EMBEDDING_MODEL")
    };
    assert!(drops("ollama"));
    assert!(!drops("gemini"));
}

#[test]
fn writes_the_operator_s_answer_and_nothing_when_the_question_was_not_asked() {
    let base = keyed(
        "openai",
        concat!("sk-proj-", "openai-key"),
        Some("openai"),
        "web",
    );
    for allow in [true, false] {
        let text = content(&WizardAnswers {
            strada_mcp_allow_project_local: Some(allow),
            ..base.clone()
        });
        holds(&text, &[&format!("STRADA_MCP_ALLOW_PROJECT_LOCAL={allow}")]);
    }
    assert!(!content(&base).contains("STRADA_MCP_ALLOW_PROJECT_LOCAL"));
}

#[test]
fn asks_only_for_an_installed_copy_inside_the_project_that_is_not_already_trusted() {
    let dir = TempDir::new().unwrap();
    let project = format!("{}/Game", dir.path());
    let inside = format!("{project}/Packages/Submodules/Strada.MCP");
    let outside = format!("{}/Strada.MCP", dir.path());
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let host = DepsHost::process(Env::new());
    let ask = |installed: bool, path: Option<&str>, env: &[(&str, &str)]| {
        let env: Env = env
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let deps = McpDeps {
            mcp_installed: installed,
            mcp_path: path,
        };
        project_local_mcp_awaiting_trust(&host, deps, &project, &env).map(str::to_owned)
    };
    assert_eq!(ask(true, Some(&inside), &[]), Some(inside.clone()));
    assert_eq!(ask(true, Some(&outside), &[]), None);
    assert_eq!(ask(false, None, &[]), None);
    let trusted = [("STRADA_MCP_ALLOW_PROJECT_LOCAL", "true")];
    assert_eq!(ask(true, Some(&inside), &trusted), None);
}

// The integration and unit files.

#[test]
fn should_generate_valid_env_and_write_it_to_disk() {
    let dir = TempDir::new().unwrap();
    let env_path = format!("{}/.env", dir.path());
    let home = sb_log::runtime_paths::home_dir();
    let text = content(&WizardAnswers {
        unity_project_path: home,
        language: "tr".to_owned(),
        ..keyed("claude", "sk-ant-test-key", None, "web")
    });
    std::fs::write(&env_path, text).unwrap();
    let written = std::fs::read_to_string(env_path).unwrap();
    holds(
        &written,
        &[
            "UNITY_PROJECT_PATH=",
            "ANTHROPIC_API_KEY='sk-ant-test-key'",
            "LANGUAGE_PREFERENCE=tr",
            "STREAMING_ENABLED=true",
        ],
    );
}

#[test]
fn should_generate_config_for_non_default_response_providers() {
    let text = content(&keyed("deepseek", "sk-deepseek-test-key", None, "cli"));
    holds(
        &text,
        &[
            "DEEPSEEK_API_KEY='sk-deepseek-test-key'",
            "PROVIDER_CHAIN=deepseek",
        ],
    );
}

#[test]
fn should_sanitize_env_values_for_injection_prevention() {
    assert_eq!(
        sanitize_env_value("value\nINJECTED=true"),
        "valueINJECTED=true"
    );
    assert_eq!(sanitize_env_value("value\r\nATTACK=1"), "valueATTACK=1");
    assert_eq!(sanitize_env_value("  padded  "), "padded");
}

#[test]
fn should_validate_unity_path_security_constraints() {
    assert!(!validate_unity_path("").valid);
    assert!(!validate_unity_path("./relative").valid);
    assert!(!validate_unity_path("/etc/shadow").valid);
    assert!(validate_unity_path(&sb_log::runtime_paths::home_dir()).valid);
}

fn refused(path: &str, part: &str) {
    let result = validate_unity_path(path);
    assert!(!result.valid);
    holds(&result.error.unwrap(), &[part]);
}

#[test]
fn should_reject_empty_path() {
    refused("", "cannot be empty");
}

#[test]
fn should_reject_relative_path() {
    refused("relative/path", "absolute");
}

#[test]
fn should_reject_non_existent_path() {
    let path = if cfg!(windows) {
        "Z:\\this\\path\\does\\not\\exist\\hopefully"
    } else {
        "/this/path/does/not/exist/hopefully"
    };
    refused(path, "does not exist");
}

#[test]
fn should_accept_valid_absolute_path_inside_home_directory() {
    assert!(validate_unity_path(&sb_log::runtime_paths::home_dir()).valid);
}

#[test]
fn should_accept_valid_absolute_path_outside_home_directory() {
    let outside = if cfg!(windows) { "C:\\Windows" } else { "/tmp" };
    assert!(validate_unity_path(outside).valid);
}

#[test]
fn should_strip_newlines_and_carriage_returns() {
    assert_eq!(sanitize_env_value("hello\nworld\r"), "helloworld");
}

#[test]
fn should_trim_whitespace() {
    assert_eq!(sanitize_env_value("  value  "), "value");
}

#[test]
fn should_generate_valid_env_content_with_required_fields() {
    let text = content(&keyed("claude", "sk-test-123", None, "web"));
    holds(
        &text,
        &[
            "UNITY_PROJECT_PATH='/Users/test/MyGame'",
            "ANTHROPIC_API_KEY='sk-test-123'",
            "DEFAULT_CHANNEL=web",
            "LANGUAGE_PREFERENCE=en",
            "STREAMING_ENABLED=true",
            "MULTI_AGENT_ENABLED=true",
            "TASK_DELEGATION_ENABLED=true",
        ],
    );
}

#[test]
fn should_detect_openai_key_format() {
    let text = content(&keyed("openai", concat!("sk-proj-", "abc123"), None, "web"));
    holds(&text, &[concat!("OPENAI_API_KEY='sk-proj-", "abc123'")]);
}

#[test]
fn should_detect_gemini_key_format() {
    let text = content(&keyed("gemini", "AIza-test", None, "web"));
    holds(&text, &["GEMINI_API_KEY='AIza-test'"]);
}

#[test]
fn should_support_additional_response_providers_such_as_deepseek() {
    let text = content(&keyed("deepseek", "sk-deepseek-test", None, "cli"));
    holds(
        &text,
        &[
            "DEEPSEEK_API_KEY='sk-deepseek-test'",
            "PROVIDER_CHAIN=deepseek",
        ],
    );
}

#[test]
fn should_support_keyless_ollama_response_workers() {
    let text = content(&WizardAnswers {
        embedding_provider: Some("ollama".to_owned()),
        ..answers("ollama", "cli")
    });
    holds(&text, &["PROVIDER_CHAIN=ollama"]);
    assert!(!text.contains("OLLAMA_API_KEY"));
}

/// `detached` of Node is `setsid`: the browser is in a session of its own.
#[cfg(unix)]
#[test]
fn a_detached_program_leads_a_session_of_its_own() {
    let dir = TempDir::new().unwrap();
    let file = format!("{}/pid", dir.path());
    let script = format!("echo $$ > '{file}.new' && mv '{file}.new' '{file}' && sleep 30");
    let env = Env::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]);
    SystemCommands
        .spawn_detached("/bin/sh", &["-c".to_owned(), script], &env, false)
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let pid: libc::pid_t = loop {
        if let Ok(text) = std::fs::read_to_string(&file) {
            break text.trim_ascii().parse().unwrap();
        }
        assert!(std::time::Instant::now() < deadline, "no program");
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    // SAFETY: asks for the session of a process, then ends that process group.
    #[allow(unsafe_code)]
    let session = unsafe {
        let session = libc::getsid(pid);
        libc::kill(-pid, libc::SIGKILL);
        session
    };
    assert_eq!(session, pid);
}

#[test]
fn the_shell_of_windows_is_the_comspec_of_the_wizard_s_environment() {
    let env = Env::from([("ComSpec".to_owned(), "C:\\other\\cmd.exe".to_owned())]);
    assert_eq!(comspec(&env), "C:\\other\\cmd.exe");
    assert_eq!(comspec(&Env::new()), "cmd.exe");
}
