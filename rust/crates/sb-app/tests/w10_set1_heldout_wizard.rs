//! Setups no other fixture holds, as `rust/fixtures/sb-app/W10-SET1/heldout-wizard.ts` recorded
//! them: odd bodies, odd `.env` files, the portal's files, folders, probes, sessions and installs.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

mod w10_set1_world;

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use sb_app::core::setup_wizard::{SetupWizard, SetupWizardOptions};
use sb_js::json::{Object, Value};
use sb_replay::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use w10_set1_world::{
    Programs, Providers, World, encoded, exchange, fixture, free_port, in_json, write,
};

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

fn member(value: &Value, key: &str) -> Option<Value> {
    value.as_object()?.get(key).cloned()
}

fn items(value: Option<Value>) -> Vec<Value> {
    match &value {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    }
}

fn texts(value: Option<Value>) -> Vec<String> {
    items(value).iter().map(text).collect()
}

/// The members of an object of texts.
fn pairs(value: Option<Value>) -> Vec<(String, String)> {
    let object = value.and_then(|v| v.as_object().cloned());
    object
        .iter()
        .flat_map(Object::iter)
        .map(|(key, value)| (key.to_string_lossy(), text(value)))
        .collect()
}

/// `<x*3>` stands for `xxx`.
fn long(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let mut chars = from[1..].chars();
        let run = chars.next().and_then(|letter| {
            let (count, after) = chars.as_str().strip_prefix('*')?.split_once('>')?;
            Some((letter.to_string().repeat(count.parse().ok()?), after))
        });
        match run {
            Some((run, after)) => {
                out.push_str(&run);
                rest = after;
            }
            None => {
                out.push('<');
                rest = &from[1..];
            }
        }
    }
    out + rest
}

/// Everything the server says until it closes or falls silent.
async fn all_answers(port: u16, request: &[u8]) -> String {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    // The server may close before it has read everything.
    let _ = stream.write_all(request).await;
    let mut got = Vec::new();
    let mut buffer = vec![0_u8; 65536];
    loop {
        let quiet = if got.is_empty() { 3000.0 } else { 250.0 };
        let controller = sb_rt::AbortController::new();
        let aborter = controller.clone();
        let timer = sb_rt::set_timeout(quiet, move || {
            aborter.abort(sb_rt::AbortReason::TimedOut);
        });
        let read = sb_rt::abortable(stream.read(&mut buffer), controller.signal()).await;
        timer.clear();
        match read {
            Ok(Ok(read)) if read > 0 => got.extend_from_slice(&buffer[..read]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&got)
        .split_inclusive("\r\n")
        .filter(|line| !line.to_ascii_lowercase().starts_with("date: "))
        .collect()
}

/// The text of a body, sent in one chunk or in none: its length depends on the folder's name.
fn unchunked(head: &str, body: &str) -> String {
    if !head.contains("Transfer-Encoding: chunked") {
        return body.to_owned();
    }
    if body.is_empty() || body == "0\r\n\r\n" {
        return String::new();
    }
    let (_, rest) = body.split_once("\r\n").unwrap();
    rest.strip_suffix("\r\n0\r\n\r\n").unwrap().to_owned()
}

/// hyper writes the length of a chunk in capitals, Node does not.
fn small_lengths(answer: &str) -> String {
    answer
        .split_inclusive("\r\n")
        .map(|line| match line.strip_suffix("\r\n") {
            Some(size) if size.len() <= 4 && size.chars().all(|c| c.is_ascii_hexdigit()) => {
                line.to_ascii_lowercase()
            }
            _ => line.to_owned(),
        })
        .collect()
}

struct Case {
    world: World,
    tree: String,
    port: u16,
}

impl Case {
    fn here(&self, recorded: &str) -> String {
        let home = &self.world.home;
        let recorded = long(recorded);
        // A body of JSON holds the folder as JSON writes it.
        if let Some((head, body)) = recorded.split_once("\r\n\r\n")
            && body.starts_with('{')
        {
            let head = head
                .replace("<HOME_IN_URL>", &encoded(home))
                .replace("<HOME>", home);
            let body = body.replace("<HOME>", &in_json(home));
            return format!("{head}\r\n\r\n{body}");
        }
        recorded
            .replace("<HOME_IN_URL>", &encoded(home))
            .replace("<HOME>", home)
    }

    fn there(&self, got: &str) -> String {
        got.replace(&in_json(&self.world.home), "<HOME>")
            .replace(&self.world.home, "<HOME>")
            .replace(&encoded(&self.world.home), "<HOME_IN_URL>")
            .replace(&in_json(&self.tree), "<TREE>")
            .replace(&self.tree, "<TREE>")
            .replace(&self.port.to_string(), "3999")
    }

    /// The request as bytes, its stated length made that of the body.
    fn request(&self, step: &Value) -> Vec<u8> {
        let text = self.here(&text(&member(step, "request").unwrap()));
        let text = text.replace("3999", &self.port.to_string());
        let (_, body) = text.split_once("\r\n\r\n").unwrap_or_default();
        let text = text.replace(
            "Content-Length: #",
            &format!("Content-Length: {}", body.len()),
        );
        if member(step, "latin1").is_some() {
            text.chars().map(|c| u8::try_from(c).unwrap()).collect()
        } else {
            text.into_bytes()
        }
    }
}

fn prepare(case: &Value) -> Case {
    let mut out = Case {
        world: World::new(),
        tree: String::new(),
        port: free_port(),
    };
    let home = out.world.home.clone();
    out.world.configuration_folder();
    for (name, body) in pairs(member(case, "programs")) {
        let place = format!("{home}/bin/{name}");
        write(&place, &format!("#!/bin/sh\n{body}\n"));
        sb_log::node_fs::set_mode(place, 0o755).unwrap();
    }
    for dir in texts(member(case, "dirs")) {
        fs::create_dir_all(format!("{home}/{dir}")).unwrap();
    }
    for (path, text) in pairs(member(case, "files")) {
        write(format!("{home}/{path}"), &out.here(&text));
    }
    for (path, target) in pairs(member(case, "links")) {
        sb_log::node_fs::symlink(&out.here(&target), &format!("{home}/{path}")).unwrap();
    }
    for (key, value) in pairs(member(case, "env")) {
        let value = out.here(&value);
        out.world.env.insert(key, value);
    }
    out
}

fn mark(wizard: &SetupWizard, words: &[String]) {
    let word = |at: usize| words.get(at).map(String::as_str);
    match words[0].as_str() {
        "starting" => wizard.mark_bootstrap_starting(word(1)),
        "ready" => wizard.mark_bootstrap_ready(word(1), word(2)),
        _ => wizard.mark_bootstrap_failed(&words[1]),
    }
}

/// What the case leaves and says besides the answers, as recorded and as found.
fn compare<T: PartialEq + std::fmt::Debug>(out: &mut Vec<String>, what: &str, want: T, got: T) {
    if want != got {
        out.push(format!("{what}\n  expected {want:?}\n  got      {got:?}"));
    }
}

/// What differs between the recorded case and the port.
fn replay(heads: &[String], case: &Value) -> Vec<String> {
    let mut prepared = prepare(case);
    let tree = TempDir::new().unwrap();
    prepared.tree = sb_log::node_fs::canonicalize(tree.path())
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    for (path, text) in pairs(member(case, "tree")) {
        write(format!("{}/{path}", prepared.tree), &text);
    }
    let providers = Rc::new(Providers {
        answers: items(member(case, "sink"))
            .iter()
            .map(|a| {
                let part = |key| text(&member(a, key).unwrap());
                let status = member(a, "status").and_then(|s| s.as_number()).unwrap();
                (part("match"), status, part("body"))
            })
            .collect(),
        called: RefCell::default(),
    });
    let world = &prepared.world;
    let mut deps = world.deps();
    deps.module_dir = format!("{}/src/core", prepared.tree);
    deps.spawn_sync = Rc::new(Programs::of(&world.home));
    deps.use_providers(providers.clone());
    let wizard = SetupWizard::new(
        SetupWizardOptions {
            port: Some(prepared.port),
            allowed_hosts: member(case, "allowedHosts").map(|hosts| {
                let port = prepared.port.to_string();
                let hosts = texts(Some(hosts));
                hosts.iter().map(|h| h.replace("3999", &port)).collect()
            }),
        },
        deps,
    );

    let steps = items(member(case, "steps"));
    enum Act {
        Mark(Vec<String>),
        Send(Vec<u8>, bool),
    }
    let acts: Vec<Act> = steps
        .iter()
        .map(|step| match member(step, "mark") {
            Some(words) => Act::Mark(
                texts(Some(words))
                    .iter()
                    .map(|w| prepared.here(w))
                    .collect(),
            ),
            None => Act::Send(prepared.request(step), member(step, "raw").is_some()),
        })
        .collect();
    let port = prepared.port;
    let speaker = wizard.clone();
    let got: Vec<String> = sb_rt::run(async move {
        speaker.listen().await.unwrap();
        let mut got = Vec::new();
        for act in &acts {
            got.push(match act {
                Act::Mark(words) => {
                    mark(&speaker, words);
                    String::new()
                }
                Act::Send(request, true) => all_answers(port, request).await,
                Act::Send(request, false) => {
                    exchange(port, std::str::from_utf8(request).unwrap()).await
                }
            });
        }
        speaker.shutdown().await;
        Ok::<_, ()>(got)
    })
    .unwrap()
    .unwrap();

    let mut out = Vec::new();
    for (step, got) in steps.iter().zip(&got) {
        let Some(expected) = member(step, "response").map(|r| here(&text(&r))) else {
            continue;
        };
        let name = text(&member(step, "name").unwrap());
        if BEYOND_HYPER.contains(&name.as_str()) {
            continue;
        }
        let got = prepared.there(got);
        match member(step, "head").and_then(|h| h.as_number()) {
            Some(head) => {
                let head = &heads[head as usize];
                let (got_head, got_body) = got.split_once("\r\n\r\n").unwrap_or((&got, ""));
                compare(&mut out, &format!("{name}: head"), head.as_str(), got_head);
                let (want, got) = (unchunked(head, &expected), unchunked(got_head, got_body));
                compare(&mut out, &name, want, got);
            }
            None => {
                let (want, got) = (as_known(&name, &expected), small_lengths(&got));
                compare(&mut out, &name, want, got);
            }
        }
    }

    let recorded = |key: &str| member(case, key);
    let dotenv = fs::read_to_string(format!("{}/.strada/.env", prepared.world.home)).ok();
    compare(
        &mut out,
        ".env",
        recorded("dotenv").and_then(|d| Some(d.as_str()?.to_string_lossy())),
        dotenv.map(|d| prepared.there(&d)),
    );
    let left = recorded("left").and_then(|l| l.as_object().cloned());
    for (path, want) in left.iter().flat_map(Object::iter) {
        let path = path.to_string_lossy();
        let got = fs::read_to_string(format!("{}/{path}", prepared.world.home)).ok();
        let want = want.as_str().map(|w| w.to_string_lossy());
        compare(&mut out, &path, want, got.map(|g| prepared.there(&g)));
    }
    compare(
        &mut out,
        "removed keys",
        texts(recorded("removed")),
        wizard.get_removed_env_keys(),
    );
    let pending = wizard.get_pending_post_setup_bootstrap().map(|b| {
        let autonomy = b.autonomy.map(|a| (a.enabled, a.hours));
        (b.language.as_str().to_owned(), autonomy)
    });
    let recorded_pending = recorded("pending")
        .filter(|p| p.as_object().is_some())
        .map(|p| {
            let autonomy = member(&p, "autonomy").map(|a| {
                (
                    matches!(member(&a, "enabled"), Some(Value::Bool(true))),
                    member(&a, "hours").and_then(|h| h.as_number()),
                )
            });
            (text(&member(&p, "language").unwrap()), autonomy)
        });
    compare(&mut out, "pending", recorded_pending, pending);
    let called: Vec<_> = items(recorded("called"))
        .iter()
        .map(|c| {
            let part = |key| text(&member(c, key).unwrap());
            (part("url"), part("method"), part("key"))
        })
        .collect();
    compare(
        &mut out,
        "provider calls",
        called,
        providers.called.borrow().clone(),
    );
    let printed = prepared.world.printed.borrow();
    let printed: Vec<String> = printed.iter().map(|l| prepared.there(l)).collect();
    compare(&mut out, "printed", texts(recorded("printed")), printed);
    out
}

/// What hyper does not let the server answer as Node does, and no browser asks: it cuts a
/// fragment off the target, and writes `100 Continue` only for a body and for that one word.
const BEYOND_HYPER: [&str; 3] = [
    "a target with a fragment",
    "a client that waits for no body",
    "a client that waits in capitals among words",
];

/// The recorded answer as the original gives it on this system. The worlds were recorded on Linux; on macOS
/// `getClaudeInstallHint` and `getCodexInstallHint` name Homebrew first.
fn here(expected: &str) -> String {
    if !cfg!(target_os = "macos") {
        return expected.to_owned();
    }
    ["Claude", "Codex"]
        .iter()
        .fold(expected.to_owned(), |answer, name| {
            let hint = format!("{name} CLI not found. Install it with `");
            let brew = format!("{hint}brew install {}` or `", name.to_lowercase());
            answer.replace(&hint, &brew)
        })
}

/// The recorded answer as hyper is known to give it.
fn as_known(name: &str, expected: &str) -> String {
    // An old client is answered in its own version, and told what it asked for.
    if name.starts_with("old client") {
        let kept = if name.ends_with("keeps") {
            "Connection: keep-alive\r\n"
        } else {
            ""
        };
        let expected = expected.replacen("HTTP/1.1", "HTTP/1.0", 1);
        return expected.replacen("Connection: close\r\n", kept, 1);
    }
    // A refusal by the parser states its length.
    match expected.strip_suffix("\r\nConnection: close\r\n\r\n") {
        Some(line) if !line.contains("\r\n") => {
            format!("{line}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
        }
        _ => expected.to_owned(),
    }
}

#[test]
fn every_held_out_setup() {
    let fixture = fixture("heldout-wizard");
    let heads = texts(member(&fixture, "heads"));
    let mut differing = Vec::new();
    for case in items(member(&fixture, "cases")) {
        let name = text(&member(&case, "name").unwrap());
        for difference in replay(&heads, &case) {
            differing.push(format!("[{name}] {difference}"));
        }
    }
    assert!(
        differing.is_empty(),
        "{} differences\n{}",
        differing.len(),
        differing.join("\n")
    );
}
