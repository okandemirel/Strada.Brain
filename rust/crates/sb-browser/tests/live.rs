//! The differential against a real browser (rust/fixtures/sb-browser/W6-BRW/live.ts): the same
//! inputs, the same pages, the same answers. It needs `node` for the page server and a Chromium:
//!
//!   SB_BROWSER_EXECUTABLE=<chrome-headless-shell> cargo test -p sb-browser \
//!       --features test-hooks --test live -- --ignored
#![cfg(feature = "test-hooks")]

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::{BrowserAutomationTool, BrowserToolDeps};
use sb_browser::playwright::PlaywrightChromium;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::json::{self, Object, Value};
use sb_net::net::{Client, Fetch, RequestInit, SocketTransport};
use sb_replay::{TempDir, load, object};
use sb_rt::{Task, sleep, start};
use sb_security::security::browser_security::{
    DispatchAgent, FetchRequest, FetchResponse, PinnedLookup, PinnedTransport, ResolvedAddress,
};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-browser/W6-BRW")
        .join(name)
}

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
        let at = url
            .find(&parsed.host)
            .map_or(url.len(), |at| at + parsed.host.len());
        let rest = url.get(at..).unwrap_or("/");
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
    let executable = std::env::var("SB_BROWSER_EXECUTABLE").expect("SB_BROWSER_EXECUTABLE");
    let cases = load(&fixture("live.json")).expect("the recording");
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
        let tool = BrowserAutomationTool::new(BrowserToolDeps {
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
        .expect("the tool");
        let mut differences = Vec::new();
        for case in &cases {
            let Value::Object(ref input) = case.input else {
                panic!("an input that is no object");
            };
            let context = ToolContext {
                project_path: root.clone(),
                working_directory: root.clone(),
                chat_id: Some("live".to_owned()),
                ..ToolContext::default()
            };
            let got = tool.run(input.clone(), context).await;
            sleep(300.0).await;
            let served = start(async move {
                let url = format!("http://127.0.0.1:{port}/__log");
                server_log(&url).await
            })
            .await;
            let mut result = Object::new();
            result.insert("content", Value::String(got.content.clone()));
            if let Some(is_error) = got.is_error {
                result.insert("isError", Value::Bool(is_error));
            }
            if let Some(metadata) = &got.metadata {
                result.insert("metadata", Value::Object(metadata.extra.clone()));
            }
            let actual = object([("result", Value::Object(result)), ("served", served)]);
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

/// What the newer driver that playwright-rs speaks to words otherwise than the original's 1.60,
/// and what the library's JSON reader cannot hold. Both sides are brought to one form in these
/// cases only.
fn known(name: &str, text: &str) -> String {
    match name {
        // The frames of the driver's own script, and of the function it was given.
        "10 evaluate" => {
            let mut parts = text.split(':');
            let mut out = parts.next().unwrap_or_default().to_owned();
            for part in parts {
                let rest = part.trim_start_matches(|c: char| c.is_ascii_digit());
                out.push(':');
                out.push_str(if rest.len() == part.len() { part } else { rest });
            }
            out
        }
        // A lone surrogate.
        "12 evaluate" => text.replace("\\ud800", "\u{fffd}"),
        // The quoting of a selector in the call log.
        "22 wait" | "23 wait" => text.replace("locator(\\\"#none\\\")", "locator('#none')"),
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
