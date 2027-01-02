//! A half-done goal tree over the change of engine (W12-BACK1): one daemon is killed while it
//! runs a part of the goal, and the other engine, started on the same home, shows the tree it
//! finds, with the state of each part, exactly as the engine that wrote it does on a copy of
//! the same home. Both ways.
//!
//! The original has no `/goal status`: every word after `/goal` but `list` and `cancel` is a
//! goal of its own (`command-handler.ts`). A saved tree is read back from the dashboard:
//! `/api/monitor/dag` and `/api/goals`.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::Command;
use std::time::{Duration, Instant};

use sb_js::json::{self, Value};
use sb_replay::shadow::WebSocket;
use sb_replay::sink::{Body, Reply, Request, Sink};

use super::common::Engine;
use super::daemons::{Place, Process};
use super::world::{self, free_port};

/// How long a state is waited for: a daemon first reads the install's sources, which keeps its
/// one thread busy for minutes in a debug build.
const PATIENCE: Duration = Duration::from_secs(600);

const FIRST: &str = "Name the three colours of the sunset.";
const SECOND: &str = "Name two birds that sing at night.";
const THIRD: &str = "Name one tree that keeps its leaves.";

type Answers = Box<dyn FnMut(&Request) -> Option<Reply> + Send>;

/// The model: a decomposition for the decomposer, no answer to the first part (the daemon is
/// killed while it waits), and one line for everything else.
fn answers() -> Answers {
    let mut plain = world::answers(|_| Some("Recorded reply.".to_owned()))();
    Box::new(move |request: &Request| {
        let body = String::from_utf8_lossy(&request.body);
        if request.target.contains("chat") && body.contains("You are a goal decomposer") {
            let tree = format!(
                r#"{{"nodes":[{{"id":"a","task":"{FIRST}","dependsOn":[]}},{{"id":"b","task":"{SECOND}","dependsOn":["a"]}},{{"id":"c","task":"{THIRD}","dependsOn":["b"]}}]}}"#
            );
            return world::answers(move |_| Some(tree.clone()))()(request);
        }
        // A part's own run: it opens with the part's task.
        if request.target.contains("chat")
            && last_user_text(&body).contains(&format!("\"content\":\"{FIRST}"))
        {
            let mut late = plain(request)?;
            let Body::Whole(bytes) = late.body.clone() else {
                return Some(late);
            };
            late.body = Body::Paced(vec![(600_000, bytes)]);
            return Some(late);
        }
        plain(request)
    })
}

/// The text of the request's last message of the user.
fn last_user_text(body: &str) -> String {
    let Ok(parsed) = json::parse(body) else {
        return String::new();
    };
    let Some(messages) = parsed.get("messages").and_then(Value::as_array) else {
        return String::new();
    };
    messages
        .iter()
        .rev()
        .find(|m| {
            m.get("role")
                .and_then(Value::as_str)
                .is_some_and(|r| r.to_string_lossy() == "user")
        })
        .and_then(|m| json::stringify(m).ok())
        .unwrap_or_default()
}

/// A browser that says one thing.
fn say(port: u16, text: &str) -> WebSocket {
    let started = Instant::now();
    let mut socket = loop {
        match WebSocket::connect(port, "/ws") {
            Ok(socket) => break socket,
            Err(e) if started.elapsed() >= PATIENCE => panic!("the web port: {e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    socket.send_text(r#"{"type":"session_init"}"#).unwrap();
    let frame = format!(
        r#"{{"type":"message","text":{},"clientMessageId":"g"}}"#,
        world::quoted(text)
    );
    socket.send_text(&frame).unwrap();
    socket
}

/// The status line and the body of `GET path`.
fn get(port: u16, path: &str) -> (String, String) {
    let started = Instant::now();
    let mut stream = loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(stream) => break stream,
            Err(e) if started.elapsed() >= PATIENCE => panic!("the dashboard: {e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut said = String::new();
    stream.read_to_string(&mut said).unwrap();
    let (head, body) = said.split_once("\r\n\r\n").unwrap();
    (head.lines().next().unwrap().to_owned(), body.to_owned())
}

fn daemon(place: &Place, engine: Engine, web: u16) -> Process {
    let args = ["start", "--channel", "web"];
    let mut daemon = Process::spawn(place.command(engine, "project", web, &args));
    daemon.up(web);
    daemon
}

/// The state of each part of the one tree, in the order of the parts, and the tree's own.
fn states(place: &Place) -> Option<(String, Vec<(String, String)>)> {
    let file = format!("{}/home/memory/goals.db", place.root);
    if !std::path::Path::new(&file).exists() {
        return None;
    }
    let db = sb_sqlite::open_existing_database(&file, true).ok()?;
    let text = |row: &json::Object, name: &str| {
        row.get(name)
            .and_then(Value::as_str)
            .map(|s| s.to_string_lossy())
            .unwrap_or_default()
    };
    let trees = sb_sqlite::all(&db, "SELECT status FROM goal_trees", &[]).ok()?;
    let parts = sb_sqlite::all(
        &db,
        "SELECT task, status FROM goal_nodes WHERE depth > 0 ORDER BY rowid",
        &[],
    )
    .ok()?;
    Some((
        text(trees.first()?, "status"),
        parts
            .iter()
            .map(|r| (text(r, "task"), text(r, "status")))
            .collect(),
    ))
}

fn copy(from: &str, to: &str) {
    let done = Command::new("/bin/cp").args(["-Rp", from, to]).status();
    assert!(done.is_ok_and(|s| s.success()), "cp {from} {to}");
}

/// `writer` leaves a half-done tree; each engine, on the same bytes, offers it.
fn one_way(writer: Engine) {
    let reader = match writer {
        Engine::Node => Engine::Rust,
        Engine::Rust => Engine::Node,
    };
    let mut place = Place::new();
    // The supervisor, which keeps each part's state in the store, takes the goal.
    place.set("SUPERVISOR_COMPLEXITY_THRESHOLD", "moderate");
    place.sink = Sink::start(answers()).unwrap();
    let origin = place.sink.origin();
    place.set("OLLAMA_BASE_URL", &origin);

    let dashboard = free_port();
    place.set("DASHBOARD_ENABLED", "true");
    place.set("DASHBOARD_PORT", &dashboard.to_string());
    let web = free_port();
    let mut first = daemon(&place, writer, web);
    let _browser = say(
        web,
        "/goal Tell me about an evening: first the colours of the sunset, then the birds that sing at night, and finally one tree that keeps its leaves.",
    );
    let started = Instant::now();
    let half = loop {
        if let Some((tree, parts)) = states(&place)
            && parts.iter().any(|(t, s)| t == FIRST && s == "executing")
        {
            break (tree, parts);
        }
        assert!(
            first.ended().is_none() && started.elapsed() < PATIENCE,
            "no part running: {:?}\n{}",
            states(&place),
            first.stdout()
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    println!("goals: {} runs the first part", writer.name());
    first.signal("-KILL");
    first.end();
    let expected = [
        (FIRST.to_owned(), "executing".to_owned()),
        (SECOND.to_owned(), "pending".to_owned()),
        (THIRD.to_owned(), "pending".to_owned()),
    ];
    assert_eq!(half, ("executing".to_owned(), expected.to_vec()));

    let home = format!("{}/home", place.root);
    let kept = format!("{}/kept", place.root);
    copy(&home, &kept);
    let root_id = {
        let db =
            sb_sqlite::open_existing_database(&format!("{home}/memory/goals.db"), true).unwrap();
        let rows = sb_sqlite::all(&db, "SELECT root_id FROM goal_trees", &[]).unwrap();
        rows[0]
            .get("root_id")
            .and_then(Value::as_str)
            .unwrap()
            .to_string_lossy()
    };
    let paths = [
        "/api/monitor/dag".to_owned(),
        format!("/api/goals?rootId={root_id}"),
    ];
    let shown = |engine: Engine| {
        std::fs::remove_dir_all(&home).unwrap();
        copy(&kept, &home);
        let web = free_port();
        let mut next = daemon(&place, engine, web);
        println!("goals: {} is up", engine.name());
        let said: Vec<(String, String)> = paths.iter().map(|p| get(dashboard, p)).collect();
        next.signal("-KILL");
        next.end();
        said
    };
    let own = shown(writer);
    for (status, body) in &own {
        assert!(status.contains("200"), "{status} {body}");
    }
    // The board shows a browser with no identity nothing of a person's task; the saved tree is
    // the second answer.
    assert_eq!(own[0].1, r#"{"dag":null}"#);
    let tree = &own[1].1;
    for task in [FIRST, SECOND, THIRD] {
        assert!(tree.contains(task), "{task} is not shown: {tree}");
    }
    assert!(tree.contains(r#""status":"executing""#), "{tree}");
    let across = shown(reader);
    assert_eq!(across, own, "written by {}", writer.name());
    println!(
        "goals: a tree of {} is shown by both alike: {}",
        writer.name(),
        own[1].1
    );
}

pub fn all() {
    one_way(Engine::Rust);
    one_way(Engine::Node);
}
