//! The differential against a real browser (rust/fixtures/sb-browser/W6-BRW/live.ts): the same
//! inputs, the same pages, the same answers. It needs `node` for the page server and a Chromium:
//!
//!   SB_BROWSER_EXECUTABLE=<chrome-headless-shell> cargo test -p sb-browser \
//!       --features test-hooks --test live -- --ignored
//!
//! The recorded call logs are coloured, so set `FORCE_COLOR=1`. `live.macos.json` holds the cases
//! the system decides (the size of a screenshot).
#![cfg(feature = "test-hooks")]

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::{
    BrowserAutomationTool, BrowserToolDeps, BrowserType, ContextOptions,
};
use sb_browser::playwright::PlaywrightChromium;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::json::{self, Object, Value};
use sb_net::net::{Client, Fetch, RequestInit, SocketTransport};
use sb_replay::{TempDir, load_here, object};
use sb_rt::{Task, sleep, start};
use sb_security::security::browser_security::{
    DispatchAgent, FetchRequest, FetchResponse, PinnedLookup, PinnedTransport, ResolvedAddress,
};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-browser/W6-BRW")
        .join(name)
}

/// The two tests count and time what they start: one at a time.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn serve() -> (Server, u16) {
    let mut child = Command::new("node")
        .arg(fixture("server.mjs"))
        // It would colour the port it prints.
        .env_remove("FORCE_COLOR")
        .stdout(Stdio::piped())
        .spawn()
        .expect("node on PATH");
    let mut line = String::new();
    BufReader::new(child.stdout.take().expect("its output"))
        .read_line(&mut line)
        .expect("a port");
    (Server(child), line.trim().parse().expect("a port"))
}

/// Every request goes to the local server, the host it was for in `x-host`.
struct Local {
    inner: SocketTransport,
    port: u16,
}

impl PinnedTransport for Local {
    fn agent(&self, lookup: PinnedLookup) -> Rc<dyn DispatchAgent> {
        self.inner.agent(lookup)
    }

    fn fetch(&self, url: &str, mut request: FetchRequest) -> Task<Result<FetchResponse, AppError>> {
        let parsed = sb_js::whatwg_url::parse_url(url, None).expect("a URL");
        request
            .headers
            .insert("x-host", Value::String(parsed.host.as_str().into()));
        let rest = url.split_once(&parsed.host).map_or("/", |(_, rest)| rest);
        self.inner
            .fetch(&format!("http://127.0.0.1:{}{rest}", self.port), request)
    }
}

fn mask(text: &str, root: &str) -> String {
    let text = text.replace(root, "$P");
    let mut parts = text.split("screenshot-");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str("screenshot-$T");
        out.push_str(part.trim_start_matches(|c: char| c.is_ascii_digit()));
    }
    out
}

#[test]
#[ignore = "needs a Chromium (SB_BROWSER_EXECUTABLE) and node"]
fn a_real_browser_answers_as_the_original_does() {
    let _alone = ONE_AT_A_TIME.lock();
    let executable = std::env::var("SB_BROWSER_EXECUTABLE").expect("SB_BROWSER_EXECUTABLE");
    let cases = load_here(&fixture("live.json")).expect("the recording");
    let (server, port) = serve();
    let logs = TempDir::new().expect("a temporary folder");
    sb_log::logger::create_logger("error", &logs.join("live.log")).expect("a logger");
    let differences = sb_rt::run(async move {
        let dir = TempDir::new().expect("a temporary folder");
        let root = std::fs::canonicalize(dir.join("."))
            .expect("the folder")
            .to_string_lossy()
            .into_owned();
        let args = vec![
            format!("--host-resolver-rules=MAP *.example 127.0.0.1:{port}"),
            "--no-proxy-server".to_owned(),
        ];
        let tool = Rc::new(
            BrowserAutomationTool::new(BrowserToolDeps {
                chromium: Rc::new(PlaywrightChromium::with_executable(Some(executable), args)),
                transport: Rc::new(Local {
                    inner: SocketTransport::default(),
                    port,
                }),
                resolver: Some(Rc::new(|_: &str| {
                    let task = Task::pending();
                    task.settle(Ok(vec![ResolvedAddress {
                        address: "93.184.216.34".to_owned(),
                        family: 4,
                    }]));
                    task
                })),
            })
            .expect("the tool"),
        );
        let mut differences = Vec::new();
        // The tool refuses a 61st call of a minute. A run that is quick enough to make one is
        // measuring its own speed: the calls are spaced as a slower machine spaces them.
        let mut made: std::collections::VecDeque<std::time::Instant> = Default::default();
        for case in &cases {
            let together = case.input.get("together").and_then(Value::as_array);
            for _ in 0..together.map_or(1, <[_]>::len) {
                if made.len() >= 60 {
                    let first = made.pop_front().expect("sixty calls");
                    let left = std::time::Duration::from_secs(61).saturating_sub(first.elapsed());
                    sleep(left.as_secs_f64() * 1000.0).await;
                }
                made.push_back(std::time::Instant::now());
            }
            let calls: Vec<Task<ToolExecutionResult>> = match together {
                Some(calls) => calls
                    .iter()
                    .map(|call| {
                        let parts = call.as_array().expect("a chat and an input");
                        let chat = parts[0].as_str().expect("a chat").to_string_lossy();
                        call_tool(&tool, &parts[1], &chat, &root)
                    })
                    .collect(),
                None => vec![call_tool(&tool, &case.input, "live", &root)],
            };
            let mut results = Vec::new();
            for call in calls {
                results.push(result_value(&call.await));
            }
            sleep(300.0).await;
            let served = start(async move {
                let url = format!("http://127.0.0.1:{port}/__log");
                server_log(&url).await
            })
            .await;
            let result = match together {
                Some(_) => Value::Array(results),
                None => results.remove(0),
            };
            let actual = object([("result", result), ("served", served)]);
            let actual = mask(&json::stringify(&actual).expect("JSON"), &root);
            let sb_replay::Outcome::Ok(expected) = &case.expect else {
                panic!("a recorded error");
            };
            let expected = json::stringify(expected).expect("JSON");
            let (actual, expected) = (known(&case.name, &actual), known(&case.name, &expected));
            if actual != expected {
                differences.push(format!(
                    "{}\n  the original: {expected}\n  the port:     {actual}",
                    case.name
                ));
            }
        }
        let _ = tool.dispose().await;
        Rc::new(differences)
    })
    .expect("a runtime");
    drop(server);
    assert!(
        differences.is_empty(),
        "{} of the cases differ:\n{}",
        differences.len(),
        differences.join("\n")
    );
}

/// The processes `pgrep` lists.
fn processes(arguments: &[&str]) -> Vec<String> {
    let listed = Command::new("pgrep")
        .args(arguments)
        .output()
        .expect("pgrep");
    let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
    listed.lines().map(str::to_owned).collect()
}

/// The driver processes this test started.
fn drivers() -> Vec<String> {
    processes(&["-P", &std::process::id().to_string(), "-f", "run-driver"])
}

#[test]
#[ignore = "needs a Chromium (SB_BROWSER_EXECUTABLE) and node"]
fn one_driver_serves_every_launch_and_is_replaced_when_it_goes() {
    let _alone = ONE_AT_A_TIME.lock();
    let executable = std::env::var("SB_BROWSER_EXECUTABLE").expect("SB_BROWSER_EXECUTABLE");
    sb_rt::run(async move {
        let options = || ContextOptions {
            viewport: Value::Null,
            user_agent: "ua".to_owned(),
            service_workers: "block",
        };
        let before = drivers();
        let program = executable.clone();
        let browsers = move || processes(&["-f", &program]);
        let others = browsers();
        let own = move || {
            let mut now = drivers();
            now.retain(|pid| !before.contains(pid));
            now
        };
        let chromium = PlaywrightChromium::with_executable(Some(executable), Vec::new());
        let (one, two) = (chromium.launch(true), chromium.launch(true));
        let one = one.await.unwrap_or_else(|e| panic!("{e}"));
        let two = two.await.unwrap_or_else(|e| panic!("{e}"));
        let held = own();
        assert_eq!(held.len(), 1);

        let context = one.new_context(options()).await;
        let context = context.unwrap_or_else(|e| panic!("{e}"));
        let page = context.new_page().await.unwrap_or_else(|e| panic!("{e}"));
        let waits = page.wait_for_timeout(&Value::Number(60_000.0));
        sleep(50.0).await;
        let killed = Command::new("kill").args(["-9", &held[0]]).status();
        assert!(killed.expect("kill").success());
        assert_eq!(
            waits.await.expect_err("the driver has gone").message,
            "page.waitForTimeout: Target page, context or browser has been closed"
        );
        assert!(context.close().await.is_ok());
        assert!(two.close().await.is_ok());

        let again = chromium
            .launch(true)
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(own().len(), 1);
        drop((page, context, one, two, again, chromium));
        for _ in 0..100 {
            if own().is_empty() && browsers() == others {
                return;
            }
            sleep(50.0).await;
        }
        panic!("a driver or a browser is left running");
    })
    .expect("a runtime");
}

fn call_tool(
    tool: &Rc<BrowserAutomationTool>,
    input: &Value,
    chat: &str,
    root: &str,
) -> Task<ToolExecutionResult> {
    let input = input.as_object().expect("an input").clone();
    let context = ToolContext {
        project_path: root.to_owned(),
        working_directory: root.to_owned(),
        chat_id: Some(chat.to_owned()),
        ..ToolContext::default()
    };
    let tool = tool.clone();
    start(async move { tool.run(input, context).await })
}

fn result_value(got: &ToolExecutionResult) -> Value {
    let mut result = Object::new();
    result.insert("content", Value::String(got.content.clone()));
    if let Some(is_error) = got.is_error {
        result.insert("isError", Value::Bool(is_error));
    }
    if let Some(metadata) = &got.metadata {
        result.insert("metadata", Value::Object(metadata.extra.clone()));
    }
    Value::Object(result)
}

/// What the newer driver that playwright-rs speaks to words otherwise than the original's 1.60.
/// Both sides are brought to one form in this case only.
fn known(name: &str, text: &str) -> String {
    match name {
        // The frames of the driver's own script, and of the function it was given.
        "10 evaluate" | "89 evaluate" | "90 evaluate" | "91 evaluate" => {
            let mut parts = text.split(':');
            let mut out = parts.next().unwrap_or_default().to_owned();
            for part in parts {
                let rest = part.trim_start_matches(|c: char| c.is_ascii_digit());
                out.push(':');
                out.push_str(if rest == part { part } else { rest });
            }
            out
        }
        _ => text.to_owned(),
    }
}

/// `GET url` of the page server, its JSON.
async fn server_log(url: &str) -> Value {
    let response = Client::global()
        .fetch(url, RequestInit::default())
        .await
        .expect("the server's log");
    let mut all = Vec::new();
    if let Some(body) = response.body {
        while let Some(chunk) = body.read().await.expect("its body") {
            all.extend_from_slice(&chunk);
        }
    }
    json::parse(&String::from_utf8_lossy(&all)).expect("JSON")
}
