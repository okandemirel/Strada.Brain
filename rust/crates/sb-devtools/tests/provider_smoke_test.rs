//! `scripts/provider-smoke.mjs`, replayed against what the original printed, sent and answered.
//! Each case runs in a copy of this program: the logger and the `.env` are read once a process.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use sb_devtools::scripts::provider_smoke::{Console, World, main as smoke};
use sb_js::json::{Value, parse};
use sb_js::whatwg_url::parse_url;
use sb_net::net::{Client, Fetch, RequestInit, Response, Thrown};
use sb_replay::sink::{Body, Reply, Request, Sink};
use sb_rt::Task;

/// A case to run instead of the test: the world it runs in.
const CHILD: &str = "W11_SMOKE_WORLD";

struct Terminal;

impl Console for Terminal {
    fn log(&self, text: &str) {
        println!("{text}");
    }

    fn error(&self, text: &str) {
        eprintln!("{text}");
    }

    fn write(&self, text: &str) {
        print!("{text}");
        std::io::Write::flush(&mut std::io::stdout()).unwrap();
    }
}

/// `fetch` as the recording's preload had it: what leaves loopback goes to the sink, the
/// provider's host first in the path.
struct ToSink {
    client: Client,
    sink: String,
}

impl Fetch for ToSink {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let url = match parse_url(url, None) {
            Some(parsed) if parsed.hostname != "127.0.0.1" => {
                // The host as written, its port included.
                let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
                let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
                format!("{}/{host}/{path}", self.sink)
            }
            _ => url.to_owned(),
        };
        self.client.fetch(&url, init)
    }
}

fn child(world: &str) -> u8 {
    let env = sb_log::runtime_paths::process_env();
    let sink = env.get("W11_SINK").unwrap();
    let argv: Vec<String> = parse(&fs::read_to_string(format!("{world}/argv.json")).unwrap())
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_string_lossy())
        .collect();
    let http = Rc::new(ToSink {
        client: Client::global(),
        sink: format!("http://127.0.0.1:{sink}"),
    });
    smoke(
        &argv,
        World {
            env,
            root: world.to_owned(),
            http,
            console: Rc::new(Terminal),
        },
    )
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-devtools/W11-COMPACT1")
}

fn text(value: &Value, key: &str) -> Option<String> {
    Some(value.get(key)?.as_str()?.to_string_lossy())
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap_or_default()
}

fn pairs(value: &Value, key: &str) -> Vec<(String, Option<String>)> {
    value
        .get(key)
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| {
                    let value = v.as_str().map(|s| s.to_string_lossy());
                    (k.to_string_lossy(), value)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn put(file: &str, content: &str) {
    fs::create_dir_all(Path::new(file).parent().unwrap()).unwrap();
    fs::write(file, content).unwrap();
}

const DIST: [&str; 4] = [
    "utils/logger.js",
    "config/config.js",
    "core/provider-config.js",
    "agents/providers/provider-registry.js",
];

fn world(case: &Value) -> String {
    let dir = std::env::temp_dir().join(format!(
        "compact1-smoke-{}-{}",
        std::process::id(),
        text(case, "name").unwrap()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let root = sb_log::node_fs::canonicalize(&dir)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    put(
        &format!("{root}/package.json"),
        "{\"name\":\"strada-brain\",\"version\":\"1.2.3\"}\n",
    );
    for dir in ["home", "project", "tmp"] {
        fs::create_dir_all(format!("{root}/{dir}")).unwrap();
    }
    let gone: Vec<String> = list(case, "nodist")
        .iter()
        .map(|v| v.as_str().unwrap().to_string_lossy())
        .collect();
    for rel in DIST {
        if !gone.iter().any(|g| g == rel) {
            put(&format!("{root}/dist/{rel}"), "");
        }
    }
    for (rel, content) in pairs(case, "files") {
        put(
            &format!("{root}/{rel}"),
            &content.unwrap().replace("<ROOT>", &root),
        );
    }
    // The fakes of the recording: the version a subscription names is found beside `codex`.
    #[cfg(unix)]
    for tool in ["claude", "codex", "security"] {
        use std::os::unix::fs::PermissionsExt;
        let file = format!("{root}/bin/{tool}");
        put(
            &file,
            &format!("#!/bin/sh\necho \"{tool} $*\" >> '{root}/calls'\nexit 1\n"),
        );
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    }
    root
}

fn reply(plan: &Value) -> Reply {
    if plan.get("hang").is_some() {
        // Longer than the probe waits for an answer.
        std::thread::sleep(std::time::Duration::from_secs(33));
        return Reply {
            status: 200,
            headers: Vec::new(),
            body: Body::Nothing,
        };
    }
    let status = match plan.get("status") {
        Some(Value::Number(n)) => *n as u16,
        _ => 200,
    };
    let mut reply = Reply::json(status, &text(plan, "body").unwrap_or_default());
    for (name, value) in pairs(plan, "headers") {
        reply.headers.retain(|(n, _)| *n != name);
        reply.headers.push((name, value.unwrap()));
    }
    reply
}

const KEPT: [&str; 7] = [
    "accept",
    "authorization",
    "x-api-key",
    "anthropic-version",
    "anthropic-beta",
    "content-type",
    "user-agent",
];

fn sent(request: &Request) -> (String, String, Vec<(String, String)>, String) {
    let headers = KEPT
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), request.header(name)?.to_owned())))
        .collect();
    (
        request.method.clone(),
        request.target.clone(),
        headers,
        String::from_utf8_lossy(&request.body).into_owned(),
    )
}

fn recorded_sent(request: &Value) -> (String, String, Vec<(String, String)>, String) {
    let sent = pairs(request, "headers");
    let headers = KEPT
        .iter()
        .filter_map(|name| {
            let (_, value) = sent.iter().find(|(k, _)| k == name)?;
            Some(((*name).to_owned(), value.clone()?))
        })
        .collect();
    (
        text(request, "method").unwrap(),
        text(request, "url").unwrap(),
        headers,
        text(request, "body").unwrap(),
    )
}

/// Token counts a server sent malformed: `sb-providers` holds a count as a number, so what the
/// original printed of an absent one (`?`) or of a text is `NaN` there. Case, original, port.
const COUNTS_THE_PROVIDERS_LOSE: [(&str, &str, &str); 2] = [
    ("claude-empty-usage", "in=NaN out=?", "in=NaN out=NaN"),
    ("ollama-odd-counts", "in=5 out=0", "in=NaN out=0"),
];

/// As the recording masked it: the world, the sink's port and the logger's clock.
fn mask(output: &[u8], root: &str, port: &str) -> String {
    let masked = String::from_utf8_lossy(output)
        .replace(root, "<ROOT>")
        .replace(&format!("127.0.0.1:{port}"), "127.0.0.1:<SINK>");
    let mut time = sb_js::Regex::new(r"\d{4}-\d\d-\d\d[ T]\d\d:\d\d:\d\d(\.\d{3}Z)?", "g").unwrap();
    time.replace(&masked, "<TIME>").unwrap()
}

fn run(case: &Value) -> Vec<String> {
    let root = world(case);
    let plans: Vec<Value> = list(case, "replies").to_vec();
    let mut served = 0;
    let sink = Sink::start(Box::new(move |_| {
        let plan = plans.get(served).or_else(|| plans.last())?;
        served += 1;
        Some(reply(plan))
    }))
    .unwrap();
    let port = sink.origin().rsplit(':').next().unwrap().to_owned();
    let resolved = |v: &str| v.replace("<ROOT>", &root).replace("<SINK>", &port);

    let argv: Vec<Value> = list(case, "argv")
        .iter()
        .map(|a| Value::from(resolved(&a.as_str().unwrap().to_string_lossy()).as_str()))
        .collect();
    put(
        &format!("{root}/argv.json"),
        &sb_js::json::stringify(&Value::Array(argv)).unwrap(),
    );

    let mut env = vec![
        ("HOME".to_owned(), format!("{root}/home")),
        ("USERPROFILE".to_owned(), format!("{root}/home")),
        ("STRADA_HOME".to_owned(), format!("{root}/home")),
        ("STRADA_SOURCE_CHECKOUT".to_owned(), "false".to_owned()),
        ("UNITY_PROJECT_PATH".to_owned(), format!("{root}/project")),
        ("TMPDIR".to_owned(), format!("{root}/tmp")),
        ("TZ".to_owned(), "UTC".to_owned()),
        ("PATH".to_owned(), format!("{root}/bin:/usr/bin:/bin")),
        ("W11_SINK".to_owned(), port.clone()),
        (CHILD.to_owned(), root.clone()),
    ];
    for (key, value) in pairs(case, "env") {
        env.retain(|(k, _)| *k != key);
        if let Some(value) = value {
            env.push((key, resolved(&value)));
        }
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .current_dir(&root)
        .env_clear()
        .envs(env)
        .output()
        .unwrap();

    let mut differences = Vec::new();
    let mut check = |what: &str, got: String, want: String| {
        if got != want {
            differences.push(format!("{what}:\n  got  {got:?}\n  want {want:?}"));
        }
    };
    let code = match case.get("code") {
        Some(Value::Number(n)) => *n as i32,
        _ => -1,
    };
    check(
        "code",
        output.status.code().unwrap_or(-1).to_string(),
        code.to_string(),
    );
    let mut stdout = text(case, "stdout").unwrap();
    for (name, original, port) in COUNTS_THE_PROVIDERS_LOSE {
        if text(case, "name").as_deref() == Some(name) {
            assert!(stdout.contains(original), "{name}: {stdout}");
            stdout = stdout.replace(original, port);
        }
    }
    check("stdout", mask(&output.stdout, &root, &port), stdout);
    check(
        "stderr",
        mask(&output.stderr, &root, &port),
        text(case, "error")
            .map(|e| format!("{e}\n"))
            .or_else(|| text(case, "stderr"))
            .unwrap_or_default(),
    );
    let got: Vec<_> = sink
        .take()
        .iter()
        .map(|r| {
            let (method, url, headers, body) = sent(r);
            let mask = |v: &str| mask(v.as_bytes(), &root, &port);
            (method, mask(&url), headers, mask(&body))
        })
        .collect();
    let want: Vec<_> = list(case, "requests").iter().map(recorded_sent).collect();
    check("requests", format!("{got:#?}"), format!("{want:#?}"));
    // What was started of `claude`, `codex` and `security`.
    let calls = fs::read(format!("{root}/calls")).unwrap_or_default();
    check(
        "calls",
        mask(&calls, &root, &port),
        text(case, "calls").unwrap_or_default(),
    );
    for (rel, want) in pairs(case, "after") {
        let found = fs::read(format!("{root}/{rel}")).ok();
        let found = found.map(|bytes| mask(&bytes, &root, &port));
        check(&rel, format!("{found:?}"), format!("{want:?}"));
    }
    fs::remove_dir_all(&root).unwrap();
    differences
}

fn main() {
    if let Some(world) = std::env::var_os(CHILD) {
        std::process::exit(i32::from(child(world.to_str().unwrap())));
    }
    // Recorded on Linux and the same everywhere but Windows, where nothing was recorded.
    if cfg!(windows) {
        return;
    }
    let file = std::env::var_os("SB_DEVTOOLS_COMPACT1_FIXTURE")
        .map_or_else(|| fixtures().join("cases.json"), PathBuf::from);
    let recorded = parse(&sb_replay::read_to_string(file).unwrap()).unwrap();
    // `cargo test <filter>` names the cases to run.
    let only: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .collect();
    let mut failed = Vec::new();
    let mut ran = 0;
    for case in list(&recorded, "smoke") {
        let name = text(case, "name").unwrap();
        if !only.is_empty() && !only.iter().any(|f| name.contains(f.as_str())) {
            continue;
        }
        ran += 1;
        let differences = run(case);
        if !differences.is_empty() {
            failed.push(format!("{name}\n{}", differences.join("\n")));
        }
    }
    assert!(!only.is_empty() || ran > 60, "too few cases: {ran}");
    println!(
        "provider smoke: {ran} recorded cases, {} differ",
        failed.len()
    );
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}
