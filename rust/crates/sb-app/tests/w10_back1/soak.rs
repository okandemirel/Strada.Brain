//! The soak: a daemon under scripted traffic for a given time, against a test home that the run
//! makes and removes. Every minute one line of what it holds; at the end a verdict.
//!
//! `SB_BACK1=soak SB_SOAK_MINUTES=480 SB_SOAK_OUT=soak.tsv cargo test --release -p sb-app \
//!  --features test-hooks --test w10_back1`
//!
//! `SB_SOAK_ENGINE` is `rust` (default), `node`, or `switch`, which stops the daemon and starts
//! the other engine on the same home every `SB_SOAK_SWITCH_MINUTES` (default 60).

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use sb_js::json::Value;

use super::common::Engine;
use super::daemons::{Place, Process, WebOf};
use super::script::Web;
use super::world;

/// Between the answer to one message and the next message, unless `SB_SOAK_PAUSE_MS` says.
const PAUSE_MS: u64 = 2000;

/// How long the reading of the vaults may take.
const LIMIT: Duration = Duration::from_secs(1800);

/// The chat takes a new identity after this many messages.
const PER_CHAT: u64 = 20;

/// What one minute's line holds.
#[derive(Clone, Copy)]
struct Sample {
    open_files: u64,
    memory_kb: u64,
}

fn setting(name: &str, otherwise: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(otherwise)
}

#[cfg(target_os = "linux")]
fn open_files(pid: u32) -> u64 {
    std::fs::read_dir(format!("/proc/{pid}/fd")).map_or(0, |d| d.count() as u64)
}

#[cfg(not(target_os = "linux"))]
fn open_files(pid: u32) -> u64 {
    let listed = std::process::Command::new("lsof")
        .args(["-p", &pid.to_string()])
        .output();
    // One line of headings.
    listed.map_or(0, |out| {
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .count()
            .saturating_sub(1) as u64
    })
}

fn memory_kb(pid: u32) -> u64 {
    let listed = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output();
    listed.ok().map_or(0, |out| {
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .unwrap_or(0)
    })
}

/// The tasks by status, as `status=count`.
fn tasks(root: &str) -> String {
    let file = format!("{root}/home/memory/tasks.db");
    let found = sb_sqlite::open_database(&file).and_then(|connection| {
        sb_sqlite::all(
            &connection,
            "SELECT status || '=' || COUNT(*) AS line FROM tasks GROUP BY status ORDER BY status",
            &[],
        )
    });
    match found {
        Ok(rows) => rows
            .iter()
            .filter_map(|row| match row.get("line") {
                Some(Value::String(line)) => Some(line.to_string_lossy()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(","),
        Err(e) => format!("unread({e})"),
    }
}

/// The bytes of every file under `folder`.
fn size(folder: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => size(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

struct Running {
    daemon: Process,
    web: u16,
    chat: WebOf,
}

/// The daemon, and how long its vaults took: time that is none of the run's.
fn start(place: &Place, engine: Engine) -> (Running, Duration) {
    let web = world::free_port();
    let args = ["start", "--channel", "web", "--daemon"];
    let mut daemon = Process::spawn(place.command(engine, "project", web, &args));
    daemon.up(web);
    let waited = indexed(&daemon);
    let running = Running {
        daemon,
        web,
        chat: Web::connect(web),
    };
    (running, waited)
}

/// The daemon reads the install folder into its vault after it has started, for minutes on a busy
/// machine, and holds more from the moment it is done. The traffic and the figures wait for that.
fn indexed(daemon: &Process) -> Duration {
    let from = Instant::now();
    loop {
        let said = daemon.stdout();
        let count = |what: &str| {
            said.lines()
                .filter(|l| l.contains("[vault]") && l.contains(what))
                .count()
        };
        if count("async init complete") >= count("registered ") {
            break;
        }
        if from.elapsed() >= LIMIT {
            panic!("the vaults were not read\n{said}");
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    println!(
        "start-up indexing done after {} s",
        from.elapsed().as_secs()
    );
    from.elapsed()
}

/// Stops it; what it said at the level of an error. With `SB_SOAK_OUT`, all it said is added to
/// `<that file>.log`.
fn stop(mut running: Running) -> Vec<String> {
    running.daemon.signal("-TERM");
    let code = running.daemon.end();
    assert_eq!(code, Some(0), "{}", running.daemon.stderr());
    let said = running.daemon.stdout() + &running.daemon.stderr();
    if let Some(mut log) = std::env::var_os("SB_SOAK_OUT") {
        log.push(".log");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log);
        file.unwrap().write_all(said.as_bytes()).unwrap();
    }
    said.lines()
        .filter(|l| l.contains("error\u{1b}") || l.contains("[error]"))
        .map(str::to_owned)
        .collect()
}

fn message(number: u64) -> String {
    match number % 10 {
        3 => "/status".to_owned(),
        7 => format!("Remember that lantern {number} lives under Assets/Art."),
        _ => format!("Question {number}?"),
    }
}

/// The middle value of `of` over a part of the samples.
fn middle(samples: &[Sample], of: fn(&Sample) -> u64) -> u64 {
    let mut values: Vec<u64> = samples.iter().map(of).collect();
    values.sort_unstable();
    values.get(values.len() / 2).copied().unwrap_or(0)
}

pub fn run() {
    let minutes = setting("SB_SOAK_MINUTES", 10).max(1);
    let every = setting("SB_SOAK_SWITCH_MINUTES", 60).max(1);
    let pause = Duration::from_millis(setting("SB_SOAK_PAUSE_MS", PAUSE_MS));
    let asked = std::env::var("SB_SOAK_ENGINE").unwrap_or_else(|_| "rust".to_owned());
    let mut engine = match asked.as_str() {
        "node" => Engine::Node,
        "rust" | "switch" => Engine::Rust,
        other => panic!("SB_SOAK_ENGINE is rust, node or switch, not {other}"),
    };
    let mut out = std::env::var_os("SB_SOAK_OUT").map(|p| std::fs::File::create(p).unwrap());
    let mut say = |line: &str| {
        println!("{line}");
        if let Some(file) = out.as_mut() {
            writeln!(file, "{line}").unwrap();
        }
    };
    let place = Place::new();
    say(&format!("soak: {minutes} minutes, engine {asked}"));
    say("minute\tengine\topen_files\tmemory_kb\thome_bytes\tmessages\ttasks");

    let (mut running, _) = start(&place, engine);
    let mut samples: Vec<Sample> = Vec::new();
    let mut errors = Vec::new();
    let mut wrong: Vec<String> = Vec::new();
    let mut messages = 0u64;
    let mut started = Instant::now();
    for minute in 1..=minutes {
        while started.elapsed() < Duration::from_secs(minute * 60) {
            messages += 1;
            if messages.is_multiple_of(PER_CHAT) {
                running.chat = Web::connect(running.web);
            }
            let text = message(messages);
            match text.as_str() {
                "/status" => running.chat.say_until(&text, "task", &mut running.daemon),
                _ => running.chat.say_and_wait(&text, &mut running.daemon),
            }
            std::thread::sleep(pause);
        }
        let sample = Sample {
            open_files: open_files(running.daemon.pid()),
            memory_kb: memory_kb(running.daemon.pid()),
        };
        say(&format!(
            "{minute}\t{}\t{}\t{}\t{}\t{messages}\t{}",
            engine.name(),
            sample.open_files,
            sample.memory_kb,
            size(Path::new(&format!("{}/home", place.root))),
            tasks(&place.root),
        ));
        samples.push(sample);
        if asked == "switch" && minute % every == 0 && minute < minutes {
            errors.extend(stop(running));
            engine = match engine {
                Engine::Rust => Engine::Node,
                Engine::Node => Engine::Rust,
            };
            let waited;
            (running, waited) = start(&place, engine);
            started += waited;
        }
    }
    running.daemon.quiet(Duration::from_secs(3));
    let left = tasks(&place.root);
    errors.extend(stop(running));

    // Growth: the last third of the run beside the first, past the first minute.
    let settled = samples
        .get(1..)
        .filter(|s| !s.is_empty())
        .unwrap_or(&samples);
    let third = settled.len().div_ceil(3);
    let first = settled.get(..third).unwrap_or(settled);
    let last = settled.get(settled.len() - third..).unwrap_or(settled);
    let files = (
        middle(first, |s| s.open_files),
        middle(last, |s| s.open_files),
    );
    let memory = (
        middle(first, |s| s.memory_kb),
        middle(last, |s| s.memory_kb),
    );
    // One engine's figures do not bound the other's.
    if asked != "switch" {
        if files.1 > files.0 + 20 {
            wrong.push(format!("open files grew from {} to {}", files.0, files.1));
        }
        if memory.1 > memory.0 + memory.0 / 2 + 100_000 {
            wrong.push(format!("memory grew from {} to {} KB", memory.0, memory.1));
        }
    }
    if left.split(',').any(|line| !line.starts_with("completed=")) {
        wrong.push(format!("tasks not completed: {left}"));
    }
    if !errors.is_empty() {
        wrong.push(format!(
            "{} error lines, the first: {}",
            errors.len(),
            errors[0]
        ));
    }
    say(&format!(
        "messages {messages}, every one answered; open files {} then {}; memory {} then {} KB",
        files.0, files.1, memory.0, memory.1
    ));
    match wrong.is_empty() {
        true => say("verdict: PASS"),
        false => say(&format!("verdict: FAIL: {}", wrong.join("; "))),
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
