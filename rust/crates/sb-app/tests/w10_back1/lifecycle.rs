//! `status`, `kill` and `restart` of each engine against a daemon of each engine, found through
//! the runtime lock and through the process list.

use std::process::Command;
use std::time::{Duration, Instant};

use sb_js::Regex;

use super::common::Engine;
use super::daemons::{Place, Process, ran};
use super::world::free_port;

const ENGINES: [Engine; 2] = [Engine::Node, Engine::Rust];

/// How the command is to find the daemon.
#[derive(Clone, Copy, Debug, PartialEq)]
enum By {
    /// The lock names it; it runs from the project, where the process list does not count it.
    Lock,
    /// It runs from the install and its lock files are gone, so only the process list has it.
    List,
}

struct Running {
    place: Place,
    daemon: Process,
    web: u16,
}

fn launch(engine: Engine, by: By, args: &[&str]) -> Running {
    let mut place = Place::new();
    if by == By::List {
        place.as_a_checkout();
    }
    let web = free_port();
    let folder = if by == By::List { "install" } else { "project" };
    let mut daemon = Process::spawn(place.command(engine, folder, web, args));
    daemon.up(web);
    if by == By::List {
        for lock in place.locks() {
            std::fs::remove_file(lock).unwrap();
        }
    }
    Running { place, daemon, web }
}

fn command(running: &Running, engine: Engine, args: &[&str]) -> Command {
    running.place.command(engine, "project", running.web, args)
}

fn names(said: &str, pid: u32) -> bool {
    let pid = pid.to_string();
    said.split(|c: char| !c.is_ascii_digit()).any(|n| n == pid)
}

/// The pids of the processes in the group of the daemon, which a supervisor's child is in too.
fn group_of(leader: u32) -> Vec<u32> {
    let out = Command::new("ps")
        .args(["-A", "-o", "pid=,pgid=,stat=,command="])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let pid: u32 = parts.next()?.parse().ok()?;
            let group: u32 = parts.next()?.parse().ok()?;
            let state = parts.next()?;
            // Not the helpers a daemon starts (the TypeScript loader's).
            let daemon = parts.any(|word| word == "start" || word == "supervise");
            (group == leader && !state.starts_with('Z') && daemon).then_some(pid)
        })
        .collect()
}

/// Which of the processes of the daemon `said` names, by their place in it.
fn named(said: &str, leader: u32, group: &[u32]) -> String {
    let mut found: Vec<&str> = group
        .iter()
        .filter(|pid| names(said, **pid))
        .map(|pid| if *pid == leader { "leader" } else { "child" })
        .collect();
    found.sort_unstable();
    found.join(" and ")
}

fn settled(mut state: impl FnMut() -> bool, patience: Duration) -> bool {
    let started = Instant::now();
    while !state() {
        if started.elapsed() > patience {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// A command's output without what differs between two runs: pids and times.
fn words(text: &str) -> String {
    let mut digits = Regex::new(r"\d+", "g").unwrap();
    digits.replace_with(text, |_| "N".to_owned()).unwrap()
}

/// `status` then `kill` by `asks`, and what became of the processes.
fn status_and_kill(daemon: Engine, asks: Engine, by: By, launch_as: &[&str]) -> String {
    let mut running = launch(daemon, by, launch_as);
    let leader = running.daemon.pid();
    let group = group_of(leader);
    let (status_code, status, err) = ran(command(&running, asks, &["status"]));
    assert_eq!(status_code, Some(0), "{asks:?} status: {status}{err}");
    let seen = named(&status, leader, &group);
    let (kill_code, killed, kill_err) = ran(command(&running, asks, &["kill"]));
    let stopped = named(&killed, leader, &group);
    // The leader ends and takes the rest, or it stays and starts another child.
    let ended = settled(
        || running.daemon.ended().is_some() && group_of(leader).is_empty(),
        Duration::from_secs(8),
    );
    let after = if ended {
        format!(
            "all ended, the leader with {:?}",
            running.daemon.ended().flatten()
        )
    } else {
        let now = group_of(leader);
        let new = now.iter().filter(|pid| !group.contains(pid)).count();
        let leader_there = now.contains(&leader);
        format!(
            "leader there {leader_there}, processes {}, new {new}",
            now.len()
        )
    };
    let lines: Vec<String> = killed.lines().chain(kill_err.lines()).map(words).collect();
    format!(
        "status names [{seen}]; kill {kill_code:?} names [{stopped}] and says {lines:?}; {after}"
    )
}

/// `restart` by `asks`: whether the daemon ends and the command serves in its place, and is
/// stopped by `kill` in turn.
fn restart(daemon: Engine, asks: Engine, by: By) -> String {
    let mut running = launch(daemon, by, &["start", "--channel", "web"]);
    let mut next = Process::spawn(command(&running, asks, &["restart", "--channel", "web"]));
    assert_eq!(running.daemon.end(), Some(0), "{}", running.daemon.stderr());
    next.up(running.web);
    let (code, out, err) = ran(command(&running, asks, &["kill"]));
    assert_eq!(code, Some(0), "{out}{err}");
    assert_eq!(next.end(), Some(0), "{}", next.stderr());
    "the old one ends, the command serves, kill stops it".to_owned()
}

type Cell = fn(Engine, Engine, By) -> String;

/// Every cell of a daemon and a command, each compared with the original against itself.
pub fn all() {
    let only = std::env::var("SB_BACK1_CELLS").ok();
    let wanted = |name: &str| {
        only.as_deref()
            .is_none_or(|o| o.split(',').any(|w| w == name))
    };
    let cells: [(&str, Cell); 3] = [
        ("kill", |d, a, by| {
            status_and_kill(d, a, by, &["start", "--channel", "web"])
        }),
        ("restart", restart),
        ("supervise", |d, a, by| {
            status_and_kill(d, a, by, &["supervise", "--channel", "web"])
        }),
    ];
    let mut wrong = Vec::new();
    for (name, cell) in cells {
        if !wanted(name) {
            continue;
        }
        for by in [By::Lock, By::List] {
            let reference = cell(Engine::Node, Engine::Node, by);
            println!("lifecycle {name} by {by:?}, the original: {reference}");
            for daemon in ENGINES {
                for asks in ENGINES {
                    if daemon == Engine::Node && asks == Engine::Node {
                        continue;
                    }
                    let found = cell(daemon, asks, by);
                    let same = found == reference;
                    println!(
                        "lifecycle {name} by {by:?}: {daemon:?} daemon, {asks:?} command: {}",
                        if same { "as the original" } else { &found }
                    );
                    if !same {
                        wrong.push(format!("{name} {by:?} {daemon:?}/{asks:?}: {found}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
