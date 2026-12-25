//! `scripts/release/cli-release-smoke.mjs`: drives the `strada` binary's CLI and daemon
//! through scripted scenarios against the mock provider, offline, in a throwaway home.
//!
//! The mock reaches the child through `NODE_OPTIONS`, which the Node the binary hands a
//! command to reads: the preload there sends every `fetch` to [`MockServer`] on loopback.
//!
//! [`MockServer`]: super::mock_kimi_hook::MockServer

mod scenarios;
mod session;

use std::fs;

use sb_log::runtime_paths::Env;

use crate::scripts::support;

pub use session::{CliSession, Pattern};

/// The fallback provider's answer, and a prompt that does not contain it: the CLI echoes the
/// prompt back, and a wait on text the echo carries would pass with no provider at all.
pub const PROVIDER_FALLBACK_ANSWER: &str = "provider fallback ok";
pub const PROVIDER_FALLBACK_PROMPT: &str =
    "Run the provider fallback smoke and reply with its one-line confirmation.";

/// Git configuration for the smoke's children: every network remote is rewritten to a
/// transport git refuses, so a clone fails at once instead of reaching a host.
pub const OFFLINE_GIT_CONFIG: &str = "[url \"smoke-offline://\"]\n\tinsteadOf = https://\n\tinsteadOf = http://\n\tinsteadOf = ssh://\n\tinsteadOf = git://\n\tinsteadOf = git@\n";

/// What a smoke child gets instead of the developer's HOME, Strada home and install root, and
/// the git configuration it reads.
#[derive(Clone, Debug)]
pub struct Sandbox {
    pub home: String,
    pub strada_home: String,
    pub install_root: String,
    pub git_config: String,
}

/// `createSmokeSandbox`.
pub fn create_smoke_sandbox(temp_root: &str) -> Sandbox {
    let home = sb_js::path::join(&[temp_root, "home"]);
    Sandbox {
        strada_home: sb_js::path::join(&[&home, ".strada"]),
        install_root: sb_js::path::join(&[temp_root, "install"]),
        git_config: sb_js::path::join(&[temp_root, "gitconfig"]),
        home,
    }
}

const CLEARED: [&str; 16] = [
    "GEMINI_API_KEY",
    "OPENAI_API_KEY",
    "OPENAI_AUTH_MODE",
    "OPENAI_CHATGPT_AUTH_FILE",
    "KIMI_API_KEY",
    "DEEPSEEK_API_KEY",
    "CLAUDE_API_KEY",
    "ANTHROPIC_API_KEY",
    "GROQ_API_KEY",
    "MISTRAL_API_KEY",
    "TOGETHER_API_KEY",
    "FIREWORKS_API_KEY",
    "QWEN_API_KEY",
    "MINIMAX_API_KEY",
    "OLLAMA_BASE_URL",
    "OLLAMA_MODEL",
];

/// `buildBaseEnv`: `process` is the tool's own environment.
pub fn build_base_env(
    process: &Env,
    memory_dir: &str,
    project_dir: &str,
    sandbox: &Sandbox,
) -> Env {
    let mut env = process.clone();
    for name in CLEARED {
        env.remove(name);
    }
    let log = sb_js::path::join(&[memory_dir, "mock-provider.log"]);
    for (name, value) in [
        // Isolation: run from the checkout, the child took the repository as its config
        // root, and dotenv refilled every key cleared above from the developer's `.env`.
        ("HOME", sandbox.home.as_str()),
        ("USERPROFILE", &sandbox.home),
        ("STRADA_HOME", &sandbox.strada_home),
        ("STRADA_INSTALL_ROOT", &sandbox.install_root),
        ("STRADA_SOURCE_CHECKOUT", "false"),
        ("GIT_CONFIG_GLOBAL", &sandbox.git_config),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        // Only the mock providers named in PROVIDER_CHAIN, never an appended real one.
        ("PROVIDER_CHAIN_STRICT", "1"),
        ("AUTO_UPDATE_ENABLED", "false"),
        ("UNITY_PROJECT_PATH", project_dir),
        ("MEMORY_DB_PATH", memory_dir),
        ("STRADA_MOCK_LOG_PATH", &log),
        ("PROVIDER_CHAIN", "kimi"),
        ("KIMI_API_KEY", "smoke-kimi-key"),
        ("STREAMING_ENABLED", "false"),
        ("RAG_ENABLED", "false"),
        ("DASHBOARD_ENABLED", "false"),
        ("ENABLE_WEBSOCKET_DASHBOARD", "false"),
        ("ENABLE_PROMETHEUS", "false"),
        ("MULTI_AGENT_ENABLED", "true"),
        ("TASK_DELEGATION_ENABLED", "true"),
        ("LOG_LEVEL", "error"),
    ] {
        env.insert(name.to_owned(), value.to_owned());
    }
    env
}

/// The script. `binary` is the `strada` under test, `repo_root` the checkout whose build it
/// runs.
pub fn main(
    env: &Env,
    repo_root: &str,
    binary: &str,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> u8 {
    let temp_root = match support::make_temp(env, "strada-release-smoke-") {
        Ok(root) => root,
        Err(e) => {
            err(&format!(
                "Error: {}",
                support::fs_error(&e, "mkdtemp", &support::tmp_dir(env))
            ));
            return 1;
        }
    };
    let result = scenarios::run(env, repo_root, binary, &temp_root, out);
    if env
        .get("STRADA_SMOKE_KEEP_TEMP")
        .is_some_and(|v| v == "true")
    {
        err(&format!("Preserving smoke temp root: {temp_root}"));
    } else {
        support::remove_all(&temp_root);
    }
    match result {
        Ok(()) => 0,
        Err(message) => {
            err(&format!("Error: {message}"));
            1
        }
    }
}

/// Writes a file of the scratch projects.
fn write(path: &str, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|e| support::fs_error(&e, "open", path))
}

fn make_dirs(path: &str) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| support::fs_error(&e, "mkdir", path))
}
