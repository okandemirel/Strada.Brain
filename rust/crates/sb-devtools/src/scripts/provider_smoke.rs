//! `scripts/provider-smoke.mjs`: one minimal completion through the configured provider order,
//! stopping at the first provider that answers.

use std::collections::HashSet;
use std::rc::Rc;

use sb_app::core::provider_config::{
    collect_provider_credentials, detect_configured_response_providers,
};
use sb_config::config::config::{load_config, load_dotenv_overlay};
use sb_config::config::config_types::Config;
use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderResponse, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::ProviderCallOptions;
use sb_js::number::number_to_string;
use sb_js::{JsString, Regex, path};
use sb_log::runtime_paths::{self, Env, RuntimePathOptions};
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_providers::agents::providers::http::Http;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_registry::{
    ProviderConfig, ProviderCredential, create_provider,
};
use sb_rt::{AbortController, AbortReason, Task};

use crate::scripts::support::{exists, uncaught};

const REQUIRED_COMPILED: [&str; 3] = [
    "config/config.js",
    "core/provider-config.js",
    "agents/providers/provider-registry.js",
];

const SYSTEM_PROMPT: &str = "You are a connectivity probe. Answer in one short word.";
const PROMPT: &str = "Reply with the single word: pong";
const PER_PROVIDER_TIMEOUT_MS: f64 = 30_000.0;

/// The process's own streams.
pub trait Console {
    /// `console.log`.
    fn log(&self, text: &str);
    /// `console.error`.
    fn error(&self, text: &str);
    /// `process.stdout.write`: no line end.
    fn write(&self, text: &str);
}

/// The `fetch` of a call whose logger throws: nothing leaves, and `sent` says it got there.
struct NeverSends(Task<Option<Result<ProviderResponse, String>>>);

impl Fetch for NeverSends {
    fn fetch(&self, _: &str, _: RequestInit) -> Task<Result<Response, Thrown>> {
        self.0.settle(None);
        Task::pending()
    }
}

/// What the script takes from its process.
pub struct World {
    pub env: Env,
    /// The checkout the script belongs to.
    pub root: String,
    /// What the providers send through.
    pub http: Http,
    pub console: Rc<dyn Console>,
}

/// `argv[argv.indexOf(name) + 1]`.
fn flag_value<'a>(argv: &'a [String], name: &str) -> Option<&'a str> {
    let at = argv.iter().position(|a| a == name)?;
    argv.get(at + 1).map(String::as_str)
}

fn normalized(name: &str) -> String {
    sb_js::to_lower_case(sb_js::trim(name))
}

/// The providers to try: the forced one, else `PROVIDER_CHAIN` as the app reads it, else what
/// the credentials name.
fn resolve_order(forced: Option<&str>, config: &Config) -> Vec<String> {
    if let Some(forced) = forced.filter(|f| !f.is_empty()) {
        return vec![normalized(forced)];
    }
    if let Some(chain) = config.provider_chain.as_deref().filter(|c| !c.is_empty()) {
        let mut seen = HashSet::new();
        let names: Vec<String> = chain
            .split(',')
            .map(normalized)
            .filter(|n| !n.is_empty() && seen.insert(n.clone()))
            .collect();
        if !names.is_empty() {
            return names;
        }
    }
    detect_configured_response_providers(config)
}

fn usable(name: &str, credential: Option<&ProviderCredential>) -> bool {
    let set = |value: &Option<String>| value.as_deref().is_some_and(|v| !v.is_empty());
    // Ollama is local and needs no key.
    name == "ollama"
        || credential.is_some_and(|c| {
            set(&c.api_key)
                || set(&c.anthropic_auth_token)
                || set(&c.openai_subscription_access_token)
                || set(&c.openai_chatgpt_auth_file)
                || c.openai_auth_mode == Some(OpenAiAuthMode::ChatgptSubscription)
                || c.anthropic_auth_mode == Some(AnthropicAuthMode::ClaudeSubscription)
        })
}

/// The reply on one line, cut at 80 UTF-16 units.
fn snippet(text: &JsString) -> String {
    let trimmed = sb_js::trim(&text.to_string_lossy()).to_owned();
    let one_line = Regex::new(r"\s+", "g")
        .and_then(|mut spaces| spaces.replace(&trimmed, " "))
        .unwrap_or(trimmed);
    let units = JsString::from(one_line.as_str());
    if units.units().len() > 80 {
        format!("{}…", units.slice(0, Some(80)).to_string_lossy())
    } else {
        one_line
    }
}

async fn probe(
    name: &str,
    config: &Config,
    credential: Option<&ProviderCredential>,
    deps: &ProviderDeps,
    console: &dyn Console,
    logger_throws: bool,
) -> Result<ProviderResponse, String> {
    // Without a level the logger throws at every line, and a call logs before it sends: a call
    // that gets as far as `fetch` is one that threw there.
    let sent: Task<Option<Result<ProviderResponse, String>>> = Task::pending();
    let unsent = logger_throws.then(|| ProviderDeps {
        http: Rc::new(NeverSends(sent.clone())),
        ..deps.clone()
    });
    let deps = unsent.as_ref().unwrap_or(deps);
    let model = config
        .provider_models
        .iter()
        .flatten()
        .find(|(provider, _)| provider == name)
        .map(|(_, model)| model.clone());
    let base_url = (name == "ollama").then(|| {
        config
            .ollama_base_url
            .clone()
            .unwrap_or_else(|| "http://localhost:11434".to_owned())
    });
    let provider = match create_provider(
        &ProviderConfig {
            name: name.to_owned(),
            credential: credential.cloned().unwrap_or_default(),
            model,
            base_url,
            account_listed_model: None,
        },
        deps,
    ) {
        Ok(provider) => provider,
        Err(e) => {
            console.log(&format!("[smoke] {name}: could not build provider — {e}"));
            return Err(e.to_string());
        }
    };

    let controller = AbortController::new();
    let aborter = controller.signal().clone();
    let abort = controller;
    let timer = sb_rt::set_timeout(PER_PROVIDER_TIMEOUT_MS, move || {
        abort.abort(AbortReason::Aborted);
    });
    console.write(&format!("[smoke] {name} ({}): calling… ", provider.name()));
    let messages = vec![ConversationMessage::User(UserMessage {
        content: UserContent::Text(JsString::from(PROMPT)),
    })];
    let options = ProviderCallOptions {
        signal: Some(aborter),
        ..ProviderCallOptions::default()
    };
    let chatting = Rc::clone(&provider);
    let call = sb_rt::start(async move {
        let answer = chatting
            .chat(
                &JsString::from(SYSTEM_PROMPT),
                messages,
                Vec::new(),
                Some(options),
            )
            .await;
        Some(answer.map_err(|e| e.to_string()))
    });
    let first = if logger_throws {
        sb_rt::race(vec![call, sent]).await.value
    } else {
        call.await
    };
    let answered = first
        .unwrap_or_else(|| Err("colors[Colorizer.allColors[lookup]] is not a function".to_owned()));
    timer.clear();
    match answered {
        Ok(response) => {
            console.log("OK");
            console.log(&format!("[smoke] ✅ ANSWERED BY: {}", provider.name()));
            console.log(&format!(
                "[smoke]    reply: \"{}\"",
                snippet(&response.text)
            ));
            if let Some(usage) = &response.usage {
                console.log(&format!(
                    "[smoke]    tokens: in={} out={}",
                    number_to_string(usage.input_tokens),
                    number_to_string(usage.output_tokens)
                ));
            }
            Ok(response)
        }
        Err(message) => {
            console.log("FAIL");
            console.log(&format!("[smoke]    {name} failed: {message}"));
            Err(message)
        }
    }
}

/// Walks the order; true when a provider answered, else the last error.
async fn walk(
    order: Vec<String>,
    config: Rc<Config>,
    deps: ProviderDeps,
    console: Rc<dyn Console>,
    logger_throws: bool,
) -> Result<(), Option<String>> {
    let credentials = collect_provider_credentials(&config);
    let mut last_error = None;
    for name in &order {
        let credential = credentials.get(name);
        if !usable(name, credential) {
            console.log(&format!("[smoke] {name}: no usable credential — skipping."));
            continue;
        }
        let console = console.as_ref();
        match probe(name, &config, credential, &deps, console, logger_throws).await {
            Ok(_) => return Ok(()),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error)
}

/// The command line.
pub fn main(argv: &[String], world: World) -> u8 {
    let World {
        env,
        root,
        http,
        console,
    } = world;
    match run(argv, env, &root, http, &console) {
        Ok(code) => code,
        Err(message) => {
            console.error(&uncaught(&message));
            1
        }
    }
}

fn run(
    argv: &[String],
    mut env: Env,
    root: &str,
    http: Http,
    console: &Rc<dyn Console>,
) -> Result<u8, String> {
    let forced = flag_value(argv, "--provider");
    let list_only = argv.iter().any(|a| a == "--list");

    for rel in REQUIRED_COMPILED {
        if !exists(&path::join(&[root, "dist", rel])) {
            console.error(&format!("[smoke] Missing compiled file: dist/{rel}"));
            console.error("[smoke] Run `npm run build` first, then re-run this script.");
            return Ok(2);
        }
    }

    // The import of the compiled configuration loads the `.env`.
    let module_dir = path::join(&[root, "dist", "config"]);
    load_dotenv_overlay(&mut env, Some(module_dir)).map_err(|e| e.to_string())?;
    let config = match load_config(Some(&env)) {
        Ok(config) => config,
        Err(e) => {
            console.error(&format!(
                "[smoke] Config is invalid: {}",
                e.message().to_string_lossy()
            ));
            console.error("[smoke] Fix .env (or run `node dist/index.js doctor`) and re-run.");
            return Ok(2);
        }
    };

    // The app's logger, quiet by default. Its file is under the configuration root.
    let config_root = runtime_paths::resolve_runtime_paths(&RuntimePathOptions {
        env: Some(env.clone()),
        module_dir: Some(path::join(&[root, "dist", "common"])),
        ..RuntimePathOptions::default()
    })
    .config_root;
    let log_file = path::resolve(&[&config_root, &config.log_file], || {
        runtime_paths::safe_current_working_directory("/")
    });
    let level = env
        .get("SMOKE_LOG_LEVEL")
        .map_or("error", String::as_str)
        .to_owned();
    sb_log::logger::create_logger(&level, &log_file).map_err(|e| e.to_string())?;

    let order = resolve_order(forced, &config);
    if order.is_empty() {
        console.log("[smoke] SKIP — no AI provider credentials are configured.");
        console.log("[smoke] Set at least one of: ANTHROPIC_API_KEY / ANTHROPIC_AUTH_TOKEN,");
        console.log("[smoke]   OPENAI_API_KEY (or ChatGPT subscription vars), KIMI_API_KEY,");
        console.log(
            "[smoke]   OPENCODE_API_KEY, GEMINI_API_KEY, DEEPSEEK_API_KEY, or PROVIDER_CHAIN=ollama.",
        );
        return Ok(0);
    }
    console.log(&format!(
        "[smoke] Configured provider order: {}",
        order.join(" → ")
    ));
    if list_only {
        console.log("[smoke] --list: not making any call.");
        return Ok(0);
    }

    let deps = ProviderDeps {
        env,
        http,
        ..ProviderDeps::default()
    };
    let console_kept = Rc::clone(console);
    let walked = sb_rt::run(walk(order, config, deps, console_kept, level.is_empty()))
        .map_err(|e| e.to_string())?;
    let Err(last_error) = walked else {
        return Ok(0);
    };
    console.error("[smoke] ❌ No configured provider answered.");
    if let Some(error) = last_error {
        console.error(&format!("[smoke]    last error: {error}"));
    }
    console.error("[smoke]    Check the credentials/network for the providers listed above.");
    Ok(1)
}
