//! The place both daemons are given: an invented home and project, programs that stand for the
//! ones no test may start, the provider's answers and the environment. A kill test builds on
//! the same.

use std::net::TcpListener;

use sb_js::json::{self, Value};
use sb_replay::shadow::{Bench, Input, Seed, Side};
use sb_replay::sink::{Reply, Request, Responder};

/// Set, this test binary is the Rust daemon.
pub const DAEMON: &str = "SB_CMP1_DAEMON";

const FAKE: &str = "#!/bin/sh\nexit 1\n";
/// `git` answers what the boot asks of a checkout and never reaches the network.
const GIT: &str = include_str!("../../../../fixtures/sb-app/W10-BOOT2/fake-git.sh");

pub fn repository() -> String {
    std::fs::canonicalize(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.."))
        .expect("the repository")
        .to_string_lossy()
        .into_owned()
}

pub fn original() -> Side {
    Side::original("src/index.ts")
}

pub fn port_side() -> Side {
    let program = std::env::current_exe().expect("this program");
    Side::new(program).env(DAEMON, "1")
}

/// A port nothing listens on now.
pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("a free port")
        .port()
}

fn program(content: &str) -> Seed {
    Seed::File {
        bytes: content.as_bytes().to_vec(),
        mode: 0o755,
    }
}

/// One chat answer for every chat request, and the model list for the rest. The kill tests
/// give their own rule instead.
pub fn answers(
    reply: impl Fn(&Request) -> Option<String> + Clone + Send + 'static,
) -> impl Fn() -> Responder {
    move || {
        let reply = reply.clone();
        Box::new(move |request: &Request| {
            let body = if request.target.contains("chat") {
                let text = reply(request)?;
                let message = format!(r#"{{"role":"assistant","content":{}}}"#, quoted(&text));
                format!(
                    r#"{{"id":"c1","object":"chat.completion","model":"invented-model","choices":[{{"index":0,"message":{message},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":10,"completion_tokens":3,"total_tokens":13}},"message":{message},"done":true}}"#
                )
            } else {
                r#"{"models":[{"name":"invented-model"}],"data":[{"id":"invented-model"}]}"#
                    .to_owned()
            };
            Some(Reply::json(200, &body))
        })
    }
}

pub fn quoted(text: &str) -> String {
    json::stringify(&Value::from(text)).expect("a string is JSON")
}

/// The home and project, and the environment of a daemon whose web channel is `web`.
pub fn input(bench: &Bench, web: u16, more: &[(&str, &str)]) -> Input {
    let root = bench.root();
    let sink = bench.sink_origin().expect("a sink");
    let mut env: Vec<(String, String)> = [
        ("UNITY_PROJECT_PATH", format!("{root}/project")),
        ("PROVIDER_CHAIN", "ollama".to_owned()),
        ("OLLAMA_BASE_URL", sink.clone()),
        ("OLLAMA_MODEL", "invented-model".to_owned()),
        ("EMBEDDING_PROVIDER", "ollama".to_owned()),
        ("RAG_ENABLED", "false".to_owned()),
        ("DASHBOARD_ENABLED", "false".to_owned()),
        ("LOG_LEVEL", "info".to_owned()),
        ("MEMORY_DB_PATH", format!("{root}/home/memory")),
        ("WEB_CHANNEL_PORT", web.to_string()),
        ("STRADA_VAULT_SELF_ENABLED", "false".to_owned()),
        ("FRAMEWORK_PROMPT_MAX_CHARS", "2000".to_owned()),
        ("STRADA_SOURCE_CHECKOUT", "false".to_owned()),
        // An install that holds almost nothing: the framework vault of the product indexes
        // the install, which would be this whole checkout.
        ("STRADA_INSTALL_ROOT", format!("{root}/install")),
        ("SB_FENCE_LOCAL", web.to_string()),
        // The port has no fence of its own, so every address but loopback goes to a proxy
        // nothing listens on. Both sides read it.
        ("HTTP_PROXY", "http://127.0.0.1:1".to_owned()),
        ("HTTPS_PROXY", "http://127.0.0.1:1".to_owned()),
        ("NO_PROXY", "127.0.0.1,localhost".to_owned()),
        (
            "PATH",
            format!("{root}/home/fakes:/usr/bin:/bin:{}", node_folder()),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    for (name, value) in more {
        env.retain(|(k, _)| k != name);
        env.push(((*name).to_owned(), (*value).to_owned()));
    }
    let mut files = vec![(
        "project/ProjectSettings/ProjectVersion.txt".to_owned(),
        Seed::text("m_EditorVersion: 6000.0.1f1\n"),
    )];
    files.push(("project/Assets".to_owned(), Seed::Dir));
    // Links, which the walk of an index leaves out and a read follows.
    for name in ["src", "node_modules"] {
        files.push((
            format!("install/{name}"),
            Seed::Link(format!("{}/{name}", repository())),
        ));
    }
    files.push((
        "install/package.json".to_owned(),
        Seed::text(r#"{"name":"strada-brain","version":"1.0.0"}"#),
    ));
    // The launcher only asks that `npm` is there.
    files.push(("home/fakes/npm".to_owned(), program("#!/bin/sh\nexit 0\n")));
    for name in ["claude", "codex", "gh", "dotnet"] {
        files.push((format!("home/fakes/{name}"), program(FAKE)));
    }
    files.push(("home/fakes/git".to_owned(), program(GIT)));
    Input {
        args: ["start", "--channel", "web"].map(str::to_owned).to_vec(),
        stdin: Vec::new(),
        env,
        files,
    }
}

/// Where `node` is: the original and what it starts find it there.
fn node_folder() -> String {
    let path = std::env::var("PATH").unwrap_or_default();
    path.split(':')
        .find(|folder| std::path::Path::new(folder).join("node").is_file())
        .expect("node on PATH")
        .to_owned()
}
