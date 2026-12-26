//! `setup-wizard.test.ts`, the routes besides the save: the hand-off, the installs, the model
//! lists and the Claude sign-in.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]
#![cfg(unix)]

mod w10_set1_world;

use std::cell::{Cell, RefCell};
use std::fs;
use std::rc::Rc;

use sb_app::core::setup_wizard::{SetupWizard, WizardDeps};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::json::{self, Value};
use sb_providers::agents::providers::provider_registry::ProviderConfig;
use sb_providers::common::claude_cli_login::ClaudeLoginStart;
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use w10_set1_world::{
    KIMI, Listing, Mock, Reply, World, assert_json, assert_matches, at, free_port, object, serve,
    settled, write,
};

fn body_of(answers: &[(&str, &str)]) -> String {
    json::stringify(&Value::Object(object(answers))).unwrap()
}

fn text(value: &Value, path: &str) -> String {
    at(value, path)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("no text at {path}"))
        .to_string_lossy()
}

/// The path as a query value.
fn encoded(path: &str) -> String {
    path.replace('/', "%2F")
}

/// The answers of one `GET` or `POST`, with the token or without.
#[derive(Clone, Copy)]
enum Ask<'a> {
    Get(&'a str),
    GetNoToken(&'a str),
    Post(&'a str, &'a str),
    PostNoToken(&'a str, &'a str),
}

/// Listens on `port`, asks, shuts down.
fn ask(wizard: &SetupWizard, port: u16, asks: &[Ask<'_>]) -> Vec<Reply> {
    let asks: Vec<(u8, String, String)> = asks
        .iter()
        .map(|ask| match *ask {
            Ask::Get(path) => (0, path.to_owned(), String::new()),
            Ask::GetNoToken(path) => (1, path.to_owned(), String::new()),
            Ask::Post(path, body) => (2, path.to_owned(), body.to_owned()),
            Ask::PostNoToken(path, body) => (3, path.to_owned(), body.to_owned()),
        })
        .collect();
    let out = serve(wizard, port, move |browser| async move {
        let mut replies = Vec::new();
        for (kind, path, body) in &asks {
            replies.push(match kind {
                0 => browser.get(path).await,
                1 => browser.get_without_token(path).await,
                2 => browser.post(path, body).await,
                _ => browser.post_without_token(path, body).await,
            });
        }
        Rc::new(replies)
    });
    Rc::into_inner(out).unwrap()
}

#[test]
fn serves_an_absolute_cross_port_ready_url_when_the_web_channel_runs_on_a_different_port_than_the_wizard()
 {
    let world = World::new();
    let port = free_port();
    let wizard = world.wizard(world.deps(), port);
    let ready = sb_app::core::setup_wizard::build_setup_ready_url(4321);
    wizard.mark_bootstrap_starting(Some("Strada is starting the main web app."));
    wizard.mark_bootstrap_ready(Some(&ready), None);
    let replies = ask(&wizard, port, &[Ask::GetNoToken("/api/setup/status")]);
    let status = replies[0].json();
    assert_eq!(text(&status, "state"), "ready");
    assert_eq!(text(&status, "readyUrl"), ready);
    assert_eq!(text(&status, "readyUrl"), "http://127.0.0.1:4321/");
}

#[test]
fn rejects_repeated_setup_api_calls_and_serves_a_handoff_page_once_configuration_has_been_saved() {
    let world = World::new();
    let port = free_port();
    let wizard = world.wizard(world.deps(), port);
    wizard.mark_bootstrap_starting(None);
    let replies = ask(
        &wizard,
        port,
        &[
            Ask::GetNoToken("/api/setup/csrf"),
            Ask::GetNoToken("/?strada-setup=1"),
        ],
    );
    assert_eq!(replies[0].status, 409);
    assert_matches(&replies[0].json(), r#"{"handoff":true}"#);
    assert_eq!(replies[1].status, 200);
    assert!(replies[1].body.contains("Configuration saved"));
    let refresh = format!("http-equiv=\"refresh\" content=\"1;url=http://127.0.0.1:{port}/\"");
    assert!(replies[1].body.contains(&refresh), "{}", replies[1].body);
}

#[test]
fn requires_csrf_for_setup_path_validation_reads() {
    let world = World::new();
    let port = free_port();
    let wizard = world.wizard(world.deps(), port);
    let url = format!("/api/setup/validate-path?path={}", encoded(&world.home));
    let replies = ask(&wizard, port, &[Ask::GetNoToken(&url), Ask::Get(&url)]);
    assert_eq!(replies[0].status, 403);
    assert_eq!(replies[1].status, 200);
    assert_matches(&replies[1].json(), r#"{"valid":true}"#);
}

#[test]
fn requires_csrf_for_setup_directory_browsing_reads() {
    let world = World::new();
    let port = free_port();
    let wizard = world.wizard(world.deps(), port);
    let url = format!("/api/setup/browse?path={}", encoded(&world.home));
    let replies = ask(&wizard, port, &[Ask::GetNoToken(&url), Ask::Get(&url)]);
    assert_eq!(replies[0].status, 403);
    assert_eq!(replies[1].status, 200);
    assert_eq!(text(&replies[1].json(), "path"), world.home);
}

#[test]
fn exposes_explicit_setup_bootstrap_status_and_allows_retry_after_failure() {
    let world = World::new();
    let port = free_port();
    let wizard = world.wizard(world.deps(), port);
    wizard.mark_bootstrap_failed("OpenAI preflight failed.");
    let replies = ask(
        &wizard,
        port,
        &[
            Ask::GetNoToken("/api/setup/status"),
            Ask::GetNoToken("/?strada-setup=1&retry=1"),
        ],
    );
    assert_json(
        &replies[0].json(),
        r#"{"state":"failed","detail":"OpenAI preflight failed."}"#,
    );
    assert_eq!(replies[1].status, 200);
    assert!(replies[1].body.contains("data-strada-setup=\"1\""));
}

const MCP_REPO: &str = "file:///nowhere/Strada.MCP";

/// A world whose MCP repository is nowhere, with the stand-ins for `git` and `npm`.
fn installing_world() -> World {
    let mut world = World::new();
    world
        .env
        .insert("STRADA_MCP_REPO_URL".to_owned(), MCP_REPO.to_owned());
    fake_installers(&world);
    world
}

/// A `git` that answers for a repository and lays a package where a submodule is added, and an
/// `npm` that succeeds. Both say what they were asked, in a file of the home.
fn fake_installers(world: &World) {
    let log = format!("{}/installers.log", world.home);
    let git = format!(
        "#!/bin/sh\necho \"git $*\" >> '{log}'\n\
         [ \"$1\" = rev-parse ] && {{ pwd; exit 0; }}\n\
         [ \"$1 $2\" = 'submodule add' ] || exit 1\n\
         mkdir -p \"$4\" && printf '%s' '{{\"name\":\"strada-mcp\",\"version\":\"9.9.9\"}}' > \"$4/package.json\"\n"
    );
    let npm = format!("#!/bin/sh\necho \"npm $*\" >> '{log}'\nexit 0\n");
    write(format!("{}/bin/git", world.home), &git);
    write(format!("{}/bin/npm", world.home), &npm);
}

fn installers_log(world: &World) -> String {
    fs::read_to_string(format!("{}/installers.log", world.home)).unwrap_or_default()
}

fn unity_folder(world: &World, name: &str, folders: &[&str]) -> String {
    let path = format!("{}/{name}", world.home);
    for folder in folders {
        fs::create_dir_all(format!("{path}/{folder}")).unwrap();
    }
    path
}

const LAYOUT: [&str; 3] = ["Assets", "ProjectSettings", "Packages"];

#[test]
fn installs_strada_mcp_through_the_setup_api_for_a_unity_project() {
    let world = installing_world();
    let project = unity_folder(&world, "mcp-project", &LAYOUT);
    write(
        format!("{project}/Packages/manifest.json"),
        "{\"dependencies\":{}}",
    );
    let port = free_port();
    let wizard = world.wizard(world.deps(), port);
    let body = body_of(&[("projectPath", &project), ("target", "packages")]);
    let replies = ask(&wizard, port, &[Ask::Post("/api/setup/install-mcp", &body)]);
    assert_eq!(replies[0].status, 200, "{}", replies[0].body);
    assert_matches(
        &replies[0].json(),
        r#"{"success":true,"isUnityProject":true,
"stradaDeps":{"mcpInstalled":true,"mcpVersion":"9.9.9"},
"install":{"target":"packages","npmInstallRan":true}}"#,
    );
    // The original replaces the installer: here the installer runs, over the stand-ins.
    let log = installers_log(&world);
    let added = format!("git submodule add {MCP_REPO} Packages/Submodules/Strada.MCP\n");
    assert!(log.contains(&added), "{log}");
    assert!(log.contains("npm install"), "{log}");
}

#[test]
fn records_consent_for_a_strada_mcp_the_operator_installed_through_the_wizard_cor_12() {
    let world = installing_world();
    world.configuration_folder();
    let project = unity_folder(&world, "mcp-trust", &LAYOUT);
    write(
        format!("{project}/Packages/manifest.json"),
        "{\"dependencies\":{}}",
    );
    let port = free_port();
    let mut deps = world.deps();
    deps.preflight = Mock::default().preflight();
    let wizard = world.wizard(deps, port);
    let install = body_of(&[("projectPath", &project), ("target", "packages")]);
    let save = body_of(&[
        ("UNITY_PROJECT_PATH", &project),
        ("PROVIDER_CHAIN", "kimi"),
        ("KIMI_API_KEY", KIMI),
        ("RAG_ENABLED", "false"),
    ]);
    let replies = ask(
        &wizard,
        port,
        &[
            Ask::Post("/api/setup/install-mcp", &install),
            Ask::Post("/api/setup", &save),
        ],
    );
    assert_eq!(replies[0].status, 200, "{}", replies[0].body);
    assert_eq!(replies[1].status, 200, "{}", replies[1].body);
    assert!(
        world
            .env_file()
            .contains("STRADA_MCP_ALLOW_PROJECT_LOCAL=true")
    );
}

#[test]
fn installs_strada_core_through_the_setup_install_dep_api() {
    let mut world = World::new();
    fake_installers(&world);
    let url = "file:///nowhere/Strada.Core";
    world
        .env
        .insert("STRADA_CORE_REPO_URL".to_owned(), url.to_owned());
    let project = unity_folder(&world, "dep-project", &LAYOUT);
    let port = free_port();
    let wizard = world.wizard(world.deps(), port);
    let body = body_of(&[("projectPath", &project), ("package", "core")]);
    let replies = ask(&wizard, port, &[Ask::Post("/api/setup/install-dep", &body)]);
    assert_eq!(replies[0].status, 200, "{}", replies[0].body);
    let installed = format!("{project}/Packages/Submodules/Strada.Core");
    let json = replies[0].json();
    assert_matches(&json, r#"{"success":true,"isUnityProject":true}"#);
    assert_eq!(text(&json, "installedPath"), installed);
    let log = installers_log(&world);
    let added = format!("git submodule add {url} Packages/Submodules/Strada.Core");
    assert!(log.contains(&added), "{log}");
}

#[test]
fn rejects_install_dep_with_invalid_package_name() {
    let world = World::new();
    let port = free_port();
    let wizard = world.wizard(world.deps(), port);
    let body = body_of(&[("projectPath", &world.home), ("package", "invalid")]);
    let replies = ask(&wizard, port, &[Ask::Post("/api/setup/install-dep", &body)]);
    assert_eq!(replies[0].status, 400);
    assert_matches(
        &replies[0].json(),
        r#"{"success":false,"error":"Invalid package: must be 'core' or 'modules'"}"#,
    );
}

/// What the probe was built with.
type Probes = Rc<RefCell<Vec<ProviderConfig>>>;

/// A wizard whose probe lists `models`, and what it was asked to build.
fn probing(
    mut deps: WizardDeps,
    world: &World,
    port: u16,
    models: &'static [&str],
) -> (SetupWizard, Probes) {
    let probes: Probes = Rc::default();
    let seen = probes.clone();
    deps.probe_factory = Rc::new(move |config| {
        seen.borrow_mut().push(config.clone());
        let models = models.iter().map(|m| (*m).to_owned()).collect();
        let listing: Rc<dyn IAIProvider> = Rc::new(Listing(models));
        Ok(listing)
    });
    (world.wizard(deps, port), probes)
}

#[test]
fn returns_200_with_an_empty_providers_array_when_no_key_is_configured_never_503() {
    let world = World::new();
    let port = free_port();
    let wizard = world.wizard(world.deps(), port);
    let replies = ask(&wizard, port, &[Ask::GetNoToken("/api/providers/models")]);
    assert_eq!(replies[0].status, 200);
    assert_json(&replies[0].json(), r#"{"providers":[]}"#);
}

#[test]
fn still_returns_503_for_other_api_providers_get_routes_during_setup() {
    let world = World::new();
    let port = free_port();
    let wizard = world.wizard(world.deps(), port);
    let replies = ask(
        &wizard,
        port,
        &[Ask::GetNoToken("/api/providers/available")],
    );
    assert_eq!(replies[0].status, 503);
}

#[test]
fn ignores_a_key_passed_via_the_query_param_and_never_probes_key_in_url_is_deprecated() {
    let world = World::new();
    let port = free_port();
    let (wizard, probes) = probing(world.deps(), &world, port, &["gpt-5.4", "gpt-5.4-mini"]);
    let url = concat!("/api/providers/models?provider=openai&key=s", "k-probe");
    let replies = ask(&wizard, port, &[Ask::GetNoToken(url)]);
    assert_eq!(replies[0].status, 200);
    assert_json(&replies[0].json(), r#"{"providers":[]}"#);
    assert!(probes.borrow().is_empty());
}

const TWO_MODELS: &str = r#"{"providers":[{"name":"openai","models":["gpt-5.4","gpt-5.4-mini"]}]}"#;

#[test]
fn warms_live_models_from_a_provider_key_already_present_in_the_environment() {
    let mut world = World::new();
    let key = concat!("s", "k-env");
    world
        .env
        .insert("OPENAI_API_KEY".to_owned(), key.to_owned());
    let port = free_port();
    let (wizard, probes) = probing(world.deps(), &world, port, &["gpt-5.4", "gpt-5.4-mini"]);
    let replies = ask(&wizard, port, &[Ask::GetNoToken("/api/providers/models")]);
    assert_eq!(replies[0].status, 200);
    assert_json(&replies[0].json(), TWO_MODELS);
    let probes = probes.borrow();
    assert_eq!(probes.len(), 1);
    assert_eq!(probes[0].name, "openai");
}

/// `POST /api/providers/models` with `body`, the probe listing `models`.
fn post_models(body: &str, models: &'static [&str]) -> (Reply, Vec<ProviderConfig>) {
    let world = World::new();
    let port = free_port();
    let (wizard, probes) = probing(world.deps(), &world, port, models);
    let mut replies = ask(
        &wizard,
        port,
        &[Ask::PostNoToken("/api/providers/models", body)],
    );
    let probes = probes.borrow().clone();
    (replies.remove(0), probes)
}

#[test]
fn probes_live_models_when_a_key_is_supplied_in_the_json_body() {
    let key = concat!("s", "k-x");
    let body = body_of(&[("provider", "openai"), ("key", key)]);
    let (reply, probes) = post_models(&body, &["gpt-5.4", "gpt-5.4-mini"]);
    assert_eq!(reply.status, 200);
    assert_json(&reply.json(), TWO_MODELS);
    assert_eq!(probes[0].name, "openai");
    assert_eq!(probes[0].credential.api_key.as_deref(), Some(key));
}

#[test]
fn threads_a_baseurl_from_the_body_to_the_probe_opencode_zen_go() {
    let url = "https://opencode.ai/zen/v1";
    let body = body_of(&[
        ("provider", "opencode"),
        ("key", concat!("s", "k-zen")),
        ("baseUrl", url),
    ]);
    let (reply, probes) = post_models(&body, &["go-1"]);
    assert_eq!(reply.status, 200);
    assert_eq!(probes[0].name, "opencode");
    assert_eq!(probes[0].base_url.as_deref(), Some(url));
    assert_json(
        &reply.json(),
        r#"{"providers":[{"name":"opencode","models":["go-1"]}]}"#,
    );
}

/// The body is answered with an empty list and nothing is probed.
fn probes_nothing(body: &str) {
    let (reply, probes) = post_models(body, &["x"]);
    assert_eq!(reply.status, 200);
    assert_json(&reply.json(), r#"{"providers":[]}"#);
    assert!(probes.is_empty());
}

#[test]
fn returns_200_empty_for_a_missing_key() {
    probes_nothing(&body_of(&[("provider", "openai")]));
}

#[test]
fn returns_200_empty_for_an_unknown_provider() {
    probes_nothing(&body_of(&[
        ("provider", "not-a-real-provider"),
        ("key", concat!("s", "k-x")),
    ]));
}

#[test]
fn returns_200_empty_when_the_probe_throws_never_crashes_setup() {
    let world = World::new();
    let port = free_port();
    let mut deps = world.deps();
    let thrown = Rc::new(Cell::new(0));
    let count = thrown.clone();
    deps.probe_factory = Rc::new(move |_| {
        count.set(count.get() + 1);
        Err(AppError::new("boom"))
    });
    let wizard = world.wizard(deps, port);
    let body = body_of(&[("provider", "openai"), ("key", concat!("s", "k-x"))]);
    let replies = ask(
        &wizard,
        port,
        &[Ask::PostNoToken("/api/providers/models", &body)],
    );
    assert_eq!(replies[0].status, 200);
    assert_json(&replies[0].json(), r#"{"providers":[]}"#);
    assert_eq!(thrown.get(), 1);
}

#[test]
fn returns_200_empty_for_malformed_empty_json_never_crashes_setup() {
    probes_nothing("{ this is not json");
}

/// A `claude` that is installed or is not, and is signed in to nothing.
struct Claude(bool);

impl SpawnSync for Claude {
    fn spawn_sync(
        &self,
        _command: &str,
        args: &[&str],
        _options: SyncOptions,
    ) -> Result<SyncResult, AppError> {
        let found = self.0 && args == ["--version"];
        Ok(SyncResult {
            status: Some(i32::from(!found)),
            ..SyncResult::default()
        })
    }
}

/// One request to a wizard over such a `claude`, and how often the sign-in was started.
fn claude_route(available: bool, token: Option<&str>, request: Ask<'_>) -> (Reply, u32) {
    let mut world = World::new();
    if let Some(token) = token {
        world
            .env
            .insert("ANTHROPIC_AUTH_TOKEN".to_owned(), token.to_owned());
    }
    let port = free_port();
    let mut deps = world.deps();
    deps.spawn_sync = Rc::new(Claude(available));
    let started = Rc::new(Cell::new(0));
    let count = started.clone();
    deps.start_claude_login = Rc::new(move || {
        count.set(count.get() + 1);
        settled(ClaudeLoginStart {
            started: true,
            url: Some("https://claude.ai/oauth?code=abc".to_owned()),
            error: None,
        })
    });
    let wizard = world.wizard(deps, port);
    let reply = ask(&wizard, port, &[request]).remove(0);
    (reply, started.get())
}

const STATUS: &str = "/api/setup/claude/status";
const SIGNIN: &str = "/api/setup/claude/signin";

#[test]
fn get_api_setup_claude_status_reports_ok_via_inspectclaudesubscriptionauth_cli_availability_never_echoing_the_token()
 {
    let token = concat!("s", "k-ant-secret-token");
    let (reply, _) = claude_route(true, Some(token), Ask::Get(STATUS));
    assert_eq!(reply.status, 200);
    let body = reply.json();
    assert_matches(&body, r#"{"ok":true,"claudeAvailable":true}"#);
    assert!(!reply.body.contains(token));
    assert_eq!(at(&body, "authToken"), None);
}

#[test]
fn get_api_setup_claude_status_reports_not_ok_when_no_auth_token_is_present() {
    let (reply, _) = claude_route(false, None, Ask::Get(STATUS));
    assert_eq!(reply.status, 200);
    let body = reply.json();
    assert_matches(&body, r#"{"ok":false,"claudeAvailable":false}"#);
    assert!(!text(&body, "issue").is_empty());
}

#[test]
fn get_api_setup_claude_status_requires_the_csrf_token() {
    let (reply, _) = claude_route(true, None, Ask::GetNoToken(STATUS));
    assert_eq!(reply.status, 403);
}

#[test]
fn post_api_setup_claude_signin_starts_claude_auth_login_and_returns_the_auth_url() {
    let (reply, started) = claude_route(true, None, Ask::Post(SIGNIN, ""));
    assert_eq!(reply.status, 200);
    assert_matches(
        &reply.json(),
        r#"{"started":true,"claudeAvailable":true,"url":"https://claude.ai/oauth?code=abc","error":null}"#,
    );
    assert_eq!(started, 1);
}

#[test]
fn post_api_setup_claude_signin_returns_an_install_hint_when_the_cli_is_missing() {
    let (reply, started) = claude_route(false, None, Ask::Post(SIGNIN, ""));
    assert_eq!(reply.status, 200);
    let body = reply.json();
    assert_matches(&body, r#"{"started":false,"claudeAvailable":false}"#);
    assert!(text(&body, "error").contains("@anthropic-ai/claude-code"));
    assert_eq!(started, 0);
}

#[test]
fn post_api_setup_claude_signin_requires_the_csrf_token() {
    let (reply, started) = claude_route(true, None, Ask::PostNoToken(SIGNIN, ""));
    assert_eq!(reply.status, 403);
    assert_eq!(started, 0);
}
