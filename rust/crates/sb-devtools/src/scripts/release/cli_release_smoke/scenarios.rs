//! The six steps, in order.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sb_js::json::{Object, Value};
use sb_log::runtime_paths::Env;
use sb_sqlite::Connection;

use super::session::{CliSession, Pattern};
use super::{
    OFFLINE_GIT_CONFIG, PROVIDER_FALLBACK_ANSWER, PROVIDER_FALLBACK_PROMPT, Sandbox,
    build_base_env, create_smoke_sandbox, write,
};
use crate::scripts::release::mock_kimi_hook::{MockServer, SHIM};
use crate::scripts::release::mock_tls_proxy::{Authority, TlsProxy};
use crate::scripts::support::{self, make_dirs, read_text};

const PAOR_RECOVERY_PROMPT: &str = "Run the PAOR recovery smoke: let the initial approach fail, then replan and create Assets/paor-proof.txt with exact content 'paor ok'.";
const ANALYSIS_CONTINUATION_PROMPT: &str = "Run the analysis continuation smoke: inspect Assets/Resources/Levels, do not hand the next step back to the user, directly inspect Level_031 if needed, and say exactly: analysis continuation ok.";
const RAPID_MESSAGE_PART_ONE: &str = "Rapid message smoke part 1: keep this request together.";
const RAPID_MESSAGE_PART_TWO: &str = "Rapid message smoke part 2: say exactly rapid batch ok.";
const CLI_CHAT_ID: &str = "cli-local";
const CLI_USER_ID: &str = "cli-user";

fn join(parts: &[&str]) -> String {
    sb_js::path::join(parts)
}

fn assert(condition: bool, message: &str) -> Result<(), String> {
    if condition {
        Ok(())
    } else {
        Err(message.to_owned())
    }
}

/// The binary under test and the mock its children are pointed at.
struct Smoke<'a> {
    env: &'a Env,
    binary: &'a str,
    sandbox: Sandbox,
    provider: Provider,
}

/// Where the scripted answers reach the program under test from.
enum Provider {
    /// A preload hands every `fetch` of the Node the binary starts to the mock.
    Preload { mock: MockServer, shim: String },
    /// The native program (`STRADA_ENGINE=rust`) reaches the mock through its proxy
    /// settings: one proxy per provider log.
    Proxy {
        certificate: String,
        authority: Arc<Authority>,
        /// By log, each started when the first session with that log is.
        proxies: RefCell<HashMap<String, TlsProxy>>,
    },
}

/// The other names a proxy is read from, which the tool's own environment may hold.
const INHERITED_PROXY: [&str; 5] = [
    "https_proxy",
    "http_proxy",
    "NO_PROXY",
    "no_proxy",
    "NODE_USE_ENV_PROXY",
];

impl Smoke<'_> {
    fn base(&self, memory_dir: &str, project_dir: &str) -> Env {
        build_base_env(self.env, memory_dir, project_dir, &self.sandbox)
    }

    /// The base environment with `more` laid over it.
    fn env_with(&self, memory_dir: &str, project_dir: &str, more: &[(&str, &str)]) -> Env {
        let mut env = self.base(memory_dir, project_dir);
        env.extend(more.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
        env
    }

    fn start(&self, args: &[&str], mut env: Env) -> Result<CliSession, String> {
        match &self.provider {
            Provider::Preload { mock, shim } => {
                let preload = format!("--import {shim}");
                let options = match env.get("NODE_OPTIONS") {
                    Some(given) if !given.is_empty() => format!("{given} {preload}"),
                    _ => preload,
                };
                env.insert("NODE_OPTIONS".to_owned(), options);
                env.insert("STRADA_SMOKE_MOCK_ORIGIN".to_owned(), mock.origin());
            }
            Provider::Proxy {
                certificate,
                authority,
                proxies,
            } => {
                let log = env
                    .get("STRADA_MOCK_LOG_PATH")
                    .ok_or("no provider log")?
                    .clone();
                let origin = match proxies.borrow_mut().entry(log) {
                    Entry::Occupied(serving) => serving.get().origin(),
                    Entry::Vacant(free) => {
                        let proxy = TlsProxy::start(Arc::clone(authority), free.key().clone())
                            .map_err(|e| e.to_string())?;
                        free.insert(proxy).origin()
                    }
                };
                for name in INHERITED_PROXY {
                    env.remove(name);
                }
                env.insert("HTTPS_PROXY".to_owned(), origin.clone());
                env.insert("HTTP_PROXY".to_owned(), origin);
                env.insert("NODE_EXTRA_CA_CERTS".to_owned(), certificate.clone());
            }
        }
        // The source launcher would rebuild a stale `dist/` before it started the program.
        env.insert("STRADA_SKIP_STALE_REBUILD".to_owned(), "1".to_owned());
        CliSession::start(self.binary, args, &self.sandbox.home, &env)
    }

    /// A read-only interactive session: `try { talk } finally { await session.close() }`.
    fn read_only(
        &self,
        memory_dir: &str,
        project_dir: &str,
        more: &[(&str, &str)],
        talk: impl FnOnce(&mut CliSession) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut all = vec![
            ("READ_ONLY_MODE", "true"),
            ("REQUIRE_EDIT_CONFIRMATION", "true"),
        ];
        all.splice(0..0, more.iter().copied());
        let session = self.start(&["cli"], self.env_with(memory_dir, project_dir, &all))?;
        closing(session, talk)
    }
}

/// An error of `close` replaces the one of the body.
fn closing(
    mut session: CliSession,
    talk: impl FnOnce(&mut CliSession) -> Result<(), String>,
) -> Result<(), String> {
    let talked = talk(&mut session);
    session.close()?;
    talked
}

const PROMPT: Pattern = Pattern::Prompt;

/// Sends a line and waits for the answer and for the next prompt.
fn exchange(session: &mut CliSession, line: &str, answer: &str) -> Result<(), String> {
    let cursor = session.length();
    session.send_line(line);
    session.wait_for(Pattern::Text(answer), 20_000, cursor)?;
    session.wait_for(PROMPT, 20_000, cursor)
}

fn open_readonly(path: &str) -> Result<Connection, String> {
    sb_sqlite::open_existing_database(path, true).map_err(|e| e.message().to_owned())
}

fn get(db: &Connection, sql: &str, params: &[&str]) -> Result<Option<Object>, String> {
    let params: Vec<Value> = params.iter().map(|p| Value::from(*p)).collect();
    sb_sqlite::get(db, sql, &params).map_err(|e| e.message().to_owned())
}

fn all(db: &Connection, sql: &str, params: &[&str]) -> Result<Vec<Object>, String> {
    let params: Vec<Value> = params.iter().map(|p| Value::from(*p)).collect();
    sb_sqlite::all(db, sql, &params).map_err(|e| e.message().to_owned())
}

fn ensure_file(path: &str) -> Result<(), String> {
    std::fs::metadata(path)
        .map(|_| ())
        .map_err(|e| support::fs_error(&e, "access", path))
}

/// `text.trim().split("\n").filter(Boolean).map((line) => JSON.parse(line))`.
fn log_entries(path: &str) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    sb_js::trim(&text)
        .split('\n')
        .filter(|l| !l.is_empty())
        .map(|l| sb_js::json::parse(l).map_err(|e| e.message))
        .collect()
}

fn text_of<'a>(value: &'a Value, key: &str) -> Option<&'a sb_js::JsString> {
    value.get(key).and_then(Value::as_str)
}

fn string_of(value: &Value, key: &str) -> Option<String> {
    text_of(value, key).map(sb_js::JsString::to_string_lossy)
}

fn is_type(entry: &Value, kinds: &[&str]) -> bool {
    string_of(entry, "type").is_some_and(|t| kinds.contains(&t.as_str()))
}

fn answered_with(entry: &Value, content: &str) -> bool {
    entry
        .get("response")
        .and_then(|r| r.get("choices"))
        .and_then(Value::as_array)
        .and_then(<[Value]>::first)
        .and_then(|c| c.get("message"))
        .and_then(|m| string_of(m, "content"))
        .is_some_and(|c| c == content)
}

fn column<'a>(row: &'a Object, name: &str) -> &'a Value {
    static UNDEFINED: Value = Value::Undefined;
    row.get(name).unwrap_or(&UNDEFINED)
}

fn is_text(value: &Value, expected: &str) -> bool {
    *value == Value::from(expected)
}

/// `value >= least` of a column: `null` counts as zero.
fn at_least(value: &Value, least: f64) -> bool {
    match value {
        Value::Null => 0.0 >= least,
        Value::Number(n) => *n >= least,
        Value::String(s) => sb_js::number::to_number(&s.to_string_lossy()) >= least,
        _ => false,
    }
}

fn wait_for_completed_delegation(
    session: &mut CliSession,
    memory_dir: &str,
    timeout_ms: u64,
) -> Result<(), String> {
    let started = Instant::now();
    let path = join(&[memory_dir, "daemon.db"]);
    while started.elapsed() < Duration::from_millis(timeout_ms) {
        // The daemon database may not exist while the session is still bootstrapping.
        if let Ok(db) = sb_sqlite::open_existing_database(&path, true)
            && let Ok(row) = get(
                &db,
                "SELECT COUNT(*) AS count FROM delegation_log WHERE status = 'completed'",
                &[],
            )
            && row.is_some_and(|r| at_least(column(&r, "count"), 1.0))
        {
            return Ok(());
        }
        session.pause(250);
    }
    Err(format!(
        "Timed out waiting for a completed delegation entry in {path}"
    ))
}

fn create_smoke_project(project: &str) -> Result<(), String> {
    for dir in [
        &["Assets"][..],
        &["Assets", "Resources", "Levels"],
        &["Packages", "com.strada.core"],
        &["Packages", "Strada.Core"],
        &["Packages", "Strada.Modules"],
        &["ProjectSettings"],
    ] {
        let mut parts = vec![project];
        parts.extend_from_slice(dir);
        make_dirs(&join(&parts))?;
    }
    write(
        &join(&[project, "Packages", "manifest.json"]),
        "{\n  \"dependencies\": {\n    \"com.strada.core\": \"file:com.strada.core\"\n  }\n}",
    )?;
    write(
        &join(&[project, "Packages", "com.strada.core", "package.json"]),
        "{\n  \"name\": \"com.strada.core\",\n  \"version\": \"0.0.0-smoke\"\n}",
    )?;
    write(
        &join(&[project, "Packages", "Strada.Core", "README.md"]),
        "# Strada.Core smoke fixture\n",
    )?;
    write(
        &join(&[project, "Packages", "Strada.Modules", "README.md"]),
        "# Strada.Modules smoke fixture\n",
    )?;
    write(
        &join(&[project, "ProjectSettings", "ProjectVersion.txt"]),
        "m_EditorVersion: 6000.0.67f1\n",
    )?;
    write(
        &join(&[project, "Assets", "Resources", "Levels", "Level_031.asset"]),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: Level_031\n  _theme: Castle\n  _difficulty: 0\n  _parMoves: 5\n  _activeMechanics: []\n",
    )
}

/// The PAOR scenario's project check, run as `npm test` by the scripted agent.
fn add_paor_proof_check(project: &str) -> Result<(), String> {
    write(
        &join(&[project, "package.json"]),
        "{\n  \"name\": \"paor-smoke-project\",\n  \"version\": \"0.0.0\",\n  \"private\": true,\n  \"scripts\": {\n    \"test\": \"node verify-paor-proof.mjs\"\n  }\n}",
    )?;
    // npm must not look for its own update from inside an offline smoke.
    write(
        &join(&[project, ".npmrc"]),
        "update-notifier=false\nfund=false\naudit=false\n",
    )?;
    write(
        &join(&[project, "verify-paor-proof.mjs"]),
        "import { readFileSync } from \"node:fs\";\nconst content = readFileSync(\"Assets/paor-proof.txt\", \"utf8\");\nif (content !== \"paor ok\\n\") {\n  console.error(`Assets/paor-proof.txt holds ${JSON.stringify(content)}`);\n  process.exit(1);\n}\nconsole.log(\"paor proof verified\");\n",
    )
}

fn interactive_memory(
    smoke: &Smoke,
    memory: &str,
    project: &str,
    out: &mut dyn FnMut(&str),
) -> Result<(), String> {
    out("1. Interactive memory smoke");
    smoke.read_only(memory, project, &[], |session| {
        session.wait_for(PROMPT, 20_000, 0)?;
        exchange(
            session,
            "My name is CodexTester",
            "Nice to meet you, CodexTester.",
        )
    })?;
    smoke.read_only(memory, project, &[], |session| {
        session.wait_for(PROMPT, 20_000, 0)?;
        exchange(session, "What is my name?", "Your name is CodexTester.")
    })?;

    let path = join(&[memory, "agentdb", "memory.db"]);
    ensure_file(&path)?;
    let db = open_readonly(&path)?;
    let row = get(
        &db,
        "SELECT display_name FROM user_profiles WHERE chat_id = ?",
        &[CLI_USER_ID],
    )?;
    assert(
        row.is_some_and(|r| is_text(column(&r, "display_name"), "CodexTester")),
        "interactive CLI should persist the captured display name",
    )
}

fn preference_persistence(
    smoke: &Smoke,
    memory: &str,
    project: &str,
    out: &mut dyn FnMut(&str),
) -> Result<(), String> {
    out("2. Natural-language preference persistence smoke");
    smoke.read_only(memory, project, &[], |session| {
        session.wait_for(PROMPT, 20_000, 0)?;
        exchange(
            session,
            "Adın Atlas olsun. Bundan sonra şu formatta cevap ver: önce kısa başlık, sonra 3 madde. Ultrathink modunu aç.",
            "Preference update acknowledged.",
        )
    })?;

    let path = join(&[memory, "agentdb", "memory.db"]);
    ensure_file(&path)?;
    let row = get(
        &open_readonly(&path)?,
        "SELECT preferences FROM user_profiles WHERE chat_id = ?",
        &[CLI_USER_ID],
    )?;
    static NULL: Value = Value::Null;
    let stored = row.as_ref().map_or(&NULL, |r| column(r, "preferences"));
    let preferences = match stored {
        Value::Null | Value::Undefined => Value::Object(Object::default()),
        Value::String(s) => sb_js::json::parse_js(s).map_err(|e| e.message)?,
        other => other.clone(),
    };
    if preferences == Value::Null {
        return Err("Cannot read properties of null (reading 'assistantName')".to_owned());
    }
    assert(
        preferences.get("assistantName") == Some(&Value::from("Atlas")),
        "preference smoke should persist the assistant name",
    )?;
    assert(
        preferences.get("ultrathinkMode") == Some(&Value::Bool(true)),
        "preference smoke should persist ultrathink mode",
    )?;
    let instruction = match preferences.get("responseFormatInstruction") {
        None | Some(Value::Null) => String::new(),
        Some(given) => sb_js::template_string(given, &mut sb_js::DepthGuard::new(512))
            .map_err(|e| e.message)?,
    };
    let units: Vec<u16> = instruction.encode_utf16().collect();
    let custom = sb_js::jsre::RegExp::from_str("önce kısa başlık", "i")
        .map_err(|e| e.message)?
        .test(&units);
    assert(
        custom,
        "preference smoke should persist the custom response format instruction",
    )?;

    smoke.read_only(memory, project, &[], |session| {
        session.wait_for(PROMPT, 20_000, 0)?;
        exchange(
            session,
            "What assistant name should you use?",
            "Assistant name: Atlas. Format: önce kısa başlık, sonra 3 madde",
        )
    })
}

fn exact_output(
    smoke: &Smoke,
    memory: &str,
    project: &str,
    out: &mut dyn FnMut(&str),
) -> Result<(), String> {
    out("3. Exact-output discipline smoke");
    smoke.read_only(memory, project, &[], |session| {
        session.wait_for(PROMPT, 20_000, 0)?;
        let cursor = session.length();
        exchange(session, "Reply with only: \"Atlas\"", "Atlas")?;
        assert(
            !session
                .since(cursor)
                .contains("Extra details that should never reach the user."),
            "exact-output smoke should suppress extra worker text and preserve the literal response only",
        )
    })
}

fn provider_fallback(
    smoke: &Smoke,
    memory: &str,
    project: &str,
    out: &mut dyn FnMut(&str),
) -> Result<(), String> {
    out("4. Provider routing and fallback smoke");
    let more = [
        ("PROVIDER_CHAIN", "kimi,qwen"),
        ("QWEN_API_KEY", "smoke-qwen-key"),
    ];
    smoke.read_only(memory, project, &more, |session| {
        session.wait_for(PROMPT, 20_000, 0)?;

        let cursor = session.length();
        session.send_line("/model kimi");
        // The soft selection's confirmation; a hard pin says "hard-pinned to".
        session.wait_for(
            Pattern::Text("Strada will bias routing toward `kimi`"),
            20_000,
            cursor,
        )?;

        let cursor = session.length();
        session.send_line(PROVIDER_FALLBACK_PROMPT);
        session.wait_for(Pattern::Text(PROVIDER_FALLBACK_ANSWER), 30_000, cursor)?;
        let output = sb_js::to_lower_case(&session.since(cursor));
        assert(
            !output.contains("could not connect to the ai provider"),
            "provider fallback smoke should recover instead of surfacing a network failure",
        )?;

        let cursor = session.length();
        session.send_line("/routing info");
        session.wait_for(Pattern::Text("*Recent Routing Decisions*"), 20_000, cursor)?;
        session.wait_for(Pattern::Text("*Recent Runtime Execution*"), 20_000, cursor)
    })?;

    let entries = log_entries(&join(&[memory, "mock-provider.log"]))?;
    // `includes`, not equality: the retry wraps the prompt in a continuation message.
    let prompted: Vec<&Value> = entries
        .iter()
        .filter(|e| {
            is_type(e, &["chat", "chat-failure"])
                && string_of(e, "lastUserText")
                    .is_some_and(|t| t.contains(PROVIDER_FALLBACK_PROMPT))
        })
        .collect();
    let at = |e: &Value, host: &str| string_of(e, "url").is_some_and(|u| u.contains(host));
    let failed_kimi = prompted
        .iter()
        .any(|e| is_type(e, &["chat-failure"]) && at(e, "api.kimi.com"));
    let qwen = prompted.iter().any(|e| {
        is_type(e, &["chat"])
            && at(e, "dashscope-intl.aliyuncs.com")
            && answered_with(e, PROVIDER_FALLBACK_ANSWER)
    });
    let answered = prompted
        .iter()
        .any(|e| is_type(e, &["chat"]) && answered_with(e, PROVIDER_FALLBACK_ANSWER));
    assert(
        answered,
        "provider routing smoke should complete with a real provider response",
    )?;
    if failed_kimi {
        assert(
            qwen,
            "provider fallback smoke should fall back to Qwen after the primary provider failure",
        )?;
    }
    Ok(())
}

/// `/what should i do next\?/i`.
fn hands_back(output: &str) -> bool {
    output
        .to_ascii_lowercase()
        .contains("what should i do next?")
}

const METRICS: &str = "SELECT task_type, completion_status, paor_iterations, tool_call_count FROM task_metrics WHERE session_id = ? ORDER BY completed_at DESC";

fn daemon(
    smoke: &Smoke,
    memory: &str,
    project: &str,
    out: &mut dyn FnMut(&str),
) -> Result<(), String> {
    out("5. Daemon autonomy, delegation, multi-agent and metrics smoke");
    let project_root = sb_js::path::dirname(project);
    let autonomy_project = join(&[&project_root, "daemon-autonomy-project"]);
    let delegation_project = join(&[&project_root, "daemon-delegation-project"]);
    let autonomy_memory = join(&[memory, "autonomy"]);
    let delegation_memory = join(&[memory, "delegation"]);
    for dir in [
        &autonomy_memory,
        &delegation_memory,
        &autonomy_project,
        &delegation_project,
    ] {
        make_dirs(dir)?;
    }
    create_smoke_project(&autonomy_project)?;
    create_smoke_project(&delegation_project)?;
    add_paor_proof_check(&delegation_project)?;

    let daemon_env = |memory_dir: &str, project_dir: &str| {
        smoke.env_with(
            memory_dir,
            project_dir,
            &[
                ("READ_ONLY_MODE", "false"),
                ("REQUIRE_EDIT_CONFIRMATION", "true"),
                ("STRADA_DAEMON_DAILY_BUDGET", "1"),
                ("TASK_DELEGATION_ENABLED", "true"),
                ("DELEGATION_TIER_CHEAP", "kimi:kimi-for-coding"),
                ("DELEGATION_TIER_STANDARD", "kimi:kimi-for-coding"),
                ("DELEGATION_TIER_PREMIUM", "kimi:kimi-for-coding"),
                ("TASK_MESSAGE_BURST_WINDOW_MS", "700"),
            ],
        )
    };
    let start = ["start", "--channel", "cli", "--daemon"];

    let session = smoke.start(&start, daemon_env(&autonomy_memory, &autonomy_project))?;
    closing(session, |session| {
        session.wait_for(PROMPT, 20_000, 0)?;

        let cursor = session.length();
        session.send_line("/autonomous on 1");
        session.wait_for(
            Pattern::Text("Autonomous mode enabled for 1 hours."),
            20_000,
            cursor,
        )?;

        let cursor = session.length();
        session.send_line(RAPID_MESSAGE_PART_ONE);
        session.send_line(RAPID_MESSAGE_PART_TWO);
        session.wait_for(Pattern::Text("rapid batch ok"), 30_000, cursor)?;
        assert(
            !sb_js::to_lower_case(&session.since(cursor)).contains("rapid batch incomplete"),
            "rapid message smoke should merge consecutive messages before task execution",
        )?;

        let cursor = session.length();
        session.send_line("Use file_write to create Assets/autonomy-proof.txt with exact content 'autonomy ok'. Do not ask for confirmation.");
        session.wait_for(Pattern::AutonomyWritten, 30_000, cursor)?;
        assert(
            !session.since(cursor).contains("Choice:"),
            "autonomous background write should not request interactive confirmation",
        )
    })?;

    let session = smoke.start(&start, daemon_env(&delegation_memory, &delegation_project))?;
    closing(session, |session| {
        session.wait_for(PROMPT, 20_000, 0)?;

        let cursor = session.length();
        session.send_line(
            "Delegate a brief release-risk analysis to a sub-agent and return the delegated conclusion.",
        );
        wait_for_completed_delegation(session, &delegation_memory, 30_000)?;
        assert(
            !hands_back(&session.since(cursor)),
            "delegation smoke should not surface a provider draft that hands work back to the user",
        )?;

        let cursor = session.length();
        session.send_line(PAOR_RECOVERY_PROMPT);
        session.wait_for(
            Pattern::Text("PAOR recovery completed after replanning."),
            40_000,
            cursor,
        )?;

        let cursor = session.length();
        session.send_line(ANALYSIS_CONTINUATION_PROMPT);
        session.wait_for(Pattern::Text("analysis continuation ok"), 40_000, cursor)?;
        assert(
            !hands_back(&session.since(cursor)),
            "analysis continuation smoke should not surface a provider draft that hands the next step back to the user",
        )
    })?;

    daemon_results(
        &autonomy_project,
        &delegation_project,
        &autonomy_memory,
        &delegation_memory,
    )
}

/// What the two daemon sessions left behind.
fn daemon_results(
    autonomy_project: &str,
    delegation_project: &str,
    autonomy_memory: &str,
    delegation_memory: &str,
) -> Result<(), String> {
    let autonomy_file = join(&[autonomy_project, "Assets", "autonomy-proof.txt"]);
    ensure_file(&autonomy_file)?;
    assert(
        read_text(&autonomy_file)? == "autonomy ok\n",
        "autonomy smoke should create the requested file without confirmation",
    )?;
    let paor_file = join(&[delegation_project, "Assets", "paor-proof.txt"]);
    ensure_file(&paor_file)?;
    assert(
        read_text(&paor_file)? == "paor ok\n",
        "PAOR smoke should recover from the failed first approach and write the proof file",
    )?;

    let autonomy_log = log_entries(&join(&[autonomy_memory, "mock-provider.log"]))?;
    let lower = |e: &Value| sb_js::to_lower_case(&string_of(e, "lastUserText").unwrap_or_default());
    let parts = |e: &Value| {
        let text = lower(e);
        (
            text.contains("rapid message smoke part 1"),
            text.contains("rapid message smoke part 2"),
        )
    };
    assert(
        autonomy_log.iter().any(|e| parts(e) == (true, true)),
        "rapid message smoke should reach the provider as one combined prompt",
    )?;
    assert(
        !autonomy_log.iter().any(|e| {
            let (one, two) = parts(e);
            one != two
        }),
        "rapid message smoke should not create split provider requests",
    )?;

    let daemon_db = open_readonly(&join(&[delegation_memory, "daemon.db"]))?;
    let agent = get(
        &daemon_db,
        "SELECT id, key, status, memory_entry_count FROM agents WHERE key = ?",
        &[&format!("cli:{CLI_CHAT_ID}")],
    )?;
    let delegations = get(
        &daemon_db,
        "SELECT COUNT(*) AS count FROM delegation_log WHERE status = 'completed'",
        &[],
    )?;
    drop(daemon_db);

    let id = agent
        .as_ref()
        .map(|a| column(a, "id").clone())
        .unwrap_or(Value::Undefined);
    let registered = match &id {
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => *n != 0.0,
        _ => false,
    };
    let Some(agent) = agent.filter(|_| registered) else {
        return Err("daemon mode should register the CLI agent".to_owned());
    };
    assert(
        is_text(column(&agent, "status"), "active"),
        "CLI agent should remain active after smoke run",
    )?;
    assert(
        at_least(column(&agent, "memory_entry_count"), 0.0),
        "agent registry row should include memory_entry_count",
    )?;
    assert(
        delegations.is_some_and(|d| at_least(column(&d, "count"), 1.0)),
        "delegation smoke should write at least one completed delegation_log row",
    )?;
    let Value::String(id) = &id else {
        return Err(support::not_a_path(&id));
    };
    ensure_file(&join(&[
        delegation_memory,
        "agents",
        &id.to_string_lossy(),
        "memory.db",
    ]))?;

    let autonomy_db = open_readonly(&join(&[autonomy_memory, "learning.db"]))?;
    let mut rows = all(&autonomy_db, METRICS, &[CLI_CHAT_ID])?;
    drop(autonomy_db);
    let learning = open_readonly(&join(&[delegation_memory, "learning.db"]))?;
    rows.extend(all(&learning, METRICS, &[CLI_CHAT_ID])?);
    // The task runs as the single node of its goal, described by the prompt and the node's
    // scope instructions.
    let paor = get(
        &learning,
        "SELECT completion_status, paor_iterations, tool_call_count FROM task_metrics WHERE session_id = ? AND task_type = 'background' AND substr(task_description, 1, length(?)) = ? ORDER BY completed_at DESC LIMIT 1",
        &[CLI_CHAT_ID, PAOR_RECOVERY_PROMPT, PAOR_RECOVERY_PROMPT],
    )?;
    // The delegated sub-agent's tool call is stored only if the learning bus reached it.
    let observed = get(
        &learning,
        "SELECT COUNT(*) AS count FROM observations WHERE session_id LIKE 'delegation-%' AND tool_name = 'list_directory'",
        &[],
    )?;
    drop(learning);
    assert(
        observed.is_some_and(|o| at_least(column(&o, "count"), 1.0)),
        "delegated sub-agent's tool call should be stored in learning.db as an observation with a delegation- session",
    )?;

    rows.retain(|r| is_text(column(r, "task_type"), "background"));
    assert(
        rows.len() >= 4,
        "daemon smoke should record background task metrics",
    )?;
    assert(
        rows.iter()
            .all(|r| is_text(column(r, "completion_status"), "success")),
        "daemon smoke background tasks should complete successfully",
    )?;
    assert(
        rows.iter()
            .any(|r| at_least(column(r, "tool_call_count"), 1.0)),
        "daemon smoke should record tool-calling background work",
    )?;
    assert(
        rows.iter()
            .any(|r| at_least(column(r, "paor_iterations"), 1.0)),
        "daemon smoke should record PAOR iterations for at least one background task",
    )?;
    let Some(paor) = paor else {
        return Err(
            "PAOR recovery smoke should record a dedicated background metric row".to_owned(),
        );
    };
    assert(
        is_text(column(&paor, "completion_status"), "success"),
        "PAOR recovery smoke should finish successfully",
    )?;
    assert(
        at_least(column(&paor, "paor_iterations"), 2.0),
        "PAOR recovery smoke should record multiple PAOR iterations after replanning",
    )?;
    assert(
        at_least(column(&paor, "tool_call_count"), 3.0),
        "PAOR recovery smoke should record the failed read, recovery write, and final verification command",
    )?;

    let delegation_log = log_entries(&join(&[delegation_memory, "mock-provider.log"]))?;
    let analysis: Vec<&Value> = delegation_log
        .iter()
        .filter(|e| {
            is_type(e, &["chat", "chat-failure"])
                && string_of(e, "lastUserText").is_some_and(|t| {
                    t.contains("analysis continuation smoke") || t.contains("[AUTONOMY REQUIRED]")
                })
        })
        .collect();
    let responses: Vec<String> = analysis
        .iter()
        .map(|e| match e.get("response") {
            None | Some(Value::Null) => "{}".to_owned(),
            Some(response) => sb_js::json::stringify(response).unwrap_or_default(),
        })
        .collect();
    assert(
        responses
            .iter()
            .any(|r| r.contains("\"name\":\"list_directory\"")),
        "analysis continuation smoke should begin with a directory inspection",
    )?;
    assert(
        analysis.iter().any(|e| {
            string_of(e, "lastUserText").is_some_and(|t| t.contains("[AUTONOMY REQUIRED]"))
        }),
        "analysis continuation smoke should reopen the loop after the provider deflects",
    )?;
    assert(
        responses
            .iter()
            .any(|r| r.contains("\"name\":\"file_read\"") && r.contains("Level_031.asset")),
        "analysis continuation smoke should directly inspect the flagged asset before concluding",
    )?;
    // The recovery was verified by the project's check, and the check passed.
    assert(
        delegation_log.iter().any(|e| {
            string_of(e, "lastToolResult").is_some_and(|t| t.contains("paor proof verified"))
        }),
        "PAOR recovery smoke should verify the proof with the project's own check before concluding",
    )
}

pub(super) fn run(
    env: &Env,
    repo_root: &str,
    binary: &str,
    temp_root: &str,
    out: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let project = join(&[temp_root, "unity-project"]);
    let memory = join(&[temp_root, "memory"]);
    let daemon_memory = join(&[temp_root, "daemon-memory"]);
    let sandbox = create_smoke_sandbox(temp_root);
    for dir in [
        &project,
        &memory,
        &daemon_memory,
        &sandbox.home,
        &sandbox.install_root,
    ] {
        make_dirs(dir)?;
    }
    write(&sandbox.git_config, OFFLINE_GIT_CONFIG)?;
    create_smoke_project(&project)?;

    let native = env.get("STRADA_ENGINE").is_some_and(|v| v == "rust");
    let app = join(&[temp_root, "app"]);
    // A packaged install under the run's own folder: see `stage_install`.
    let staged = support::stage_install(repo_root, binary, &app)?;
    let provider = if native {
        support::bar_node_product(repo_root, &app)?;
        let authority = Arc::new(Authority::new()?);
        let certificate = join(&[temp_root, "mock-ca.pem"]);
        authority.write_certificate(&certificate)?;
        Provider::Proxy {
            certificate,
            authority,
            proxies: RefCell::default(),
        }
    } else {
        let shim_path = join(&[temp_root, "mock-fetch-shim.mjs"]);
        write(&shim_path, SHIM)?;
        Provider::Preload {
            mock: MockServer::start().map_err(|e| e.to_string())?,
            shim: support::file_url(&shim_path),
        }
    };
    let smoke = Smoke {
        env,
        binary: &staged,
        sandbox,
        provider,
    };

    let pause = || std::thread::sleep(Duration::from_millis(200));
    interactive_memory(&smoke, &memory, &project, out)?;
    pause();
    preference_persistence(&smoke, &memory, &project, out)?;
    pause();
    exact_output(&smoke, &memory, &project, out)?;
    pause();
    provider_fallback(&smoke, &memory, &project, out)?;
    pause();
    daemon(&smoke, &daemon_memory, &project, out)?;
    out("6. Release smoke passed");
    Ok(())
}
