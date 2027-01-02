//! A kill at each durable write, in both directions: the remains are copied, each engine is
//! started on its own copy, sent one more message, and its stores are compared with what the
//! engine that was killed makes of them.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use sb_replay::shadow::{Crash, Running, ShadowError, Side};

use super::common::Engine;
use super::compare::{self, Stores};
use super::script::Web;
use super::scripts::{KINDS, Kind, World};

/// Whether a crash point is a write that outlives the process.
pub fn is_write(point: &str) -> bool {
    let Some((phase, rest)) = point.split_once(' ') else {
        return false;
    };
    if phase != "before" {
        return false;
    }
    if rest.starts_with("fs ") {
        return true;
    }
    let sql = rest.strip_prefix("sql ").unwrap_or_default();
    // A store's schema is one text, which may begin with a comment.
    if sql.starts_with("--") {
        return true;
    }
    let word = sql
        .split([' ', '('])
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    [
        "INSERT", "UPDATE", "DELETE", "REPLACE", "COMMIT", "CREATE", "ALTER", "DROP",
    ]
    .contains(&word.as_str())
}

/// The world of a kind with what it starts from on disk, kept under `start`.
fn prepared(kind: Kind) -> World {
    let world = World::new(kind);
    if kind == Kind::Written {
        let node = Engine::Node.side();
        world
            .bench
            .drive(&node, &world.input, |running| {
                world.act(running, 0).map(drop)
            })
            .unwrap_or_else(|e| panic!("{e}"));
        world.bench.snapshot("start").unwrap();
    }
    world
}

/// Runs the script of the world on `side` from its start, with `crash`.
fn turn(
    world: &World,
    side: &Side,
    crash: Option<&Crash>,
) -> Result<sb_replay::shadow::Effects, ShadowError> {
    let turn = usize::from(world.kind == Kind::Written);
    // A point of the teardown is reached after the script, when the process is told to stop.
    let act = |running: &mut Running<'_>| world.act(running, turn).map(drop);
    if world.kind == Kind::Written {
        world.bench.restore("start").unwrap();
        world.bench.drive_here(side, &world.input, crash, act)
    } else {
        match crash {
            None => world.bench.drive(side, &world.input, act),
            Some(crash) => world.bench.drive_to_crash(side, &world.input, crash, act),
        }
    }
}

/// The write points of one turn of `kind` on `engine`: each point's name and how often it came.
pub fn points(engine: Engine, kind: Kind) -> BTreeMap<String, u32> {
    let world = prepared(kind);
    let trace = tempfile::NamedTempFile::new().unwrap();
    let side: Side = engine
        .side()
        .env("SB_CRASH_TRACE", trace.path().as_os_str());
    turn(&world, &side, None).unwrap_or_else(|e| panic!("{e}"));
    let mut counts = BTreeMap::new();
    for line in std::fs::read_to_string(trace.path()).unwrap().lines() {
        if is_write(line) {
            *counts.entry(line.to_owned()).or_insert(0) += 1;
        }
    }
    // A sweep whose points do not hold the stores' own files has lost its hook. Elsewhere than on
    // Linux `files.rs` does not stand in front of `open`.
    let hooked = cfg!(target_os = "linux") || engine == Engine::Node;
    let files = ["fs write vectors.f64", "fs write metadata.json"];
    for file in files.iter().filter(|_| hooked) {
        let point = format!("before {file}");
        assert!(
            counts.contains_key(&point),
            "{engine:?} {kind:?}: no {point}"
        );
    }
    counts
}

/// One more message after the restart: the daemon continues from what it found.
fn recover(world: &World, side: &Side) -> Result<(Stores, Vec<String>, String), String> {
    world.release();
    let effects = world
        .bench
        .drive_here(side, &world.input, None, |running| {
            world.ready(running)?;
            let mut client = Web::open(running, world.web)?;
            client.rest(running)?;
            client.say(&"After the restart.".into(), "r1", running)?;
            client.until(running, "the answer", |f| f.contains("Recorded reply."))?;
            client.rest(running)
        })
        .map_err(|e| e.to_string())?;
    if effects.exit.code != Some(0) || effects.left_running {
        return Err(format!(
            "ended {:?}, left running {}",
            effects.exit, effects.left_running
        ));
    }
    let asked = effects
        .requests
        .iter()
        .filter(|r| r.target.contains("chat"))
        .map(|r| r.target.clone())
        .collect();
    let listed = model_list_story(&effects);
    Ok((
        compare::stores(&effects, &world.bench, world.web),
        asked,
        listed,
    ))
}

/// What a daemon asked for beside the chat, and what it said about a provider's model list: told
/// where the two engines' model catalogues differ.
fn model_list_story(effects: &sb_replay::shadow::Effects) -> String {
    let asked: Vec<&str> = effects
        .requests
        .iter()
        .filter(|r| !r.target.contains("chat"))
        .map(|r| r.target.as_str())
        .collect();
    let said = String::from_utf8_lossy(&effects.stdout);
    let about: Vec<&str> = said.lines().filter(|l| l.contains("odel list")).collect();
    format!("asked {asked:?}; said {about:?}")
}

/// What an engine that is stuck waits for, without the frames it was sent till then.
fn stuck_at(error: &str) -> String {
    let what = error.split("; frames").next().unwrap_or_default();
    what.lines().next().unwrap_or_default().to_owned()
}

/// A difference the two engines have over the same remains that is not a lost or doubled write.
fn expected(difference: &str) -> bool {
    compare::of_a_left_out_table(difference) || compare::of_the_vector_index(difference)
}

#[derive(Debug)]
enum Outcome {
    Same,
    NotReached,
    /// Neither engine gets going again on the remains.
    BothStuck(String),
    Differs(Vec<String>),
    Failed(String),
}

/// A project lock without an owner is judged by the age of its folder. The two engines recover
/// one after the other, so it would be older for the second: both are given one past the limit.
fn age_ownerless_locks(folder: &Path) {
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        if !entry.file_type().unwrap().is_dir() {
            continue;
        }
        if entry.file_name() == "project-write.lock" && !path.join("owner").exists() {
            let old = std::time::SystemTime::now() - Duration::from_secs(660);
            std::fs::File::open(&path)
                .unwrap()
                .set_modified(old)
                .unwrap();
        } else {
            age_ownerless_locks(&path);
        }
    }
}

/// Kills `killed` at the `nth` time it reaches `point`, and lets each engine go on from there.
fn one(world: &World, killed: Engine, point: &str, nth: u32) -> Outcome {
    let crash = Crash::at(point, nth);
    match turn(world, &killed.side(), Some(&crash)) {
        Ok(_) => {}
        Err(ShadowError::NotReached { .. }) => return Outcome::NotReached,
        Err(e) => return Outcome::Failed(format!("the killed run: {e}")),
    }
    age_ownerless_locks(Path::new(&world.bench.root()));
    world.bench.snapshot("crashed").unwrap();
    let own = recover(world, &killed.side());
    world.bench.restore("crashed").unwrap();
    let other = match killed {
        Engine::Node => Engine::Rust,
        Engine::Rust => Engine::Node,
    };
    let across = recover(world, &other.side());
    let (own, across) = match (own, across) {
        (Ok(own), Ok(across)) => (own, across),
        // The engine that was killed does not get going again either: nothing to hold the
        // other one to but that it waits for the same.
        (Err(own), Err(across)) => {
            let (own, across) = (stuck_at(&own), stuck_at(&across));
            return if own == across {
                Outcome::BothStuck(own)
            } else {
                Outcome::Differs(vec![format!(
                    "{} is stuck: {own}; {}: {across}",
                    killed.name(),
                    other.name()
                )])
            };
        }
        (Err(e), Ok(_)) => {
            return Outcome::Differs(vec![format!(
                "{} is stuck on its own remains and {} is not: {e}",
                killed.name(),
                other.name()
            )]);
        }
        (Ok(_), Err(e)) => return Outcome::Failed(format!("{} recovering: {e}", other.name())),
    };
    let mut found: Vec<String> = compare::differences(&own.0, &across.0)
        .into_iter()
        .filter(|d| !expected(d))
        .collect();
    if found.iter().any(|d| d.contains("model-catalog")) {
        found.push(format!("{}: {}", killed.name(), own.2));
        found.push(format!("{}: {}", other.name(), across.2));
    }
    if own.1 != across.1 {
        found.push(format!(
            "chat requests after the restart: {} by {}, {} by {}",
            own.1.len(),
            killed.name(),
            across.1.len(),
            other.name()
        ));
    }
    if found.is_empty() {
        Outcome::Same
    } else {
        Outcome::Differs(found)
    }
}

struct Job {
    kind: Kind,
    killed: Engine,
    point: String,
    nth: u32,
}

/// Which times a point is stopped at. `SB_BACK1_POINTS` keeps the points whose name holds it.
#[derive(Clone, Copy, PartialEq)]
pub enum Reach {
    /// A few points of one script, for a short look: `SB_BACK1=kill-sample`.
    Sample,
    /// Every time of every point of the chat script; of the others (which reach the same
    /// statements, the project's some thousands of times) the first time.
    All,
    /// The last time of each point that is reached more than once, of the other scripts.
    Last,
}

fn jobs(kinds: &[Kind], reach: Reach) -> Vec<Job> {
    let mut out = Vec::new();
    for &kind in kinds {
        for killed in [Engine::Node, Engine::Rust] {
            let found = points(killed, kind);
            let only = std::env::var("SB_BACK1_POINTS").unwrap_or_default();
            let found = found.into_iter().filter(|(point, _)| point.contains(&only));
            for (index, (point, count)) in found.enumerate() {
                let times: Vec<u32> = match reach {
                    Reach::Sample if index % 16 == 0 => vec![1],
                    Reach::Sample => Vec::new(),
                    Reach::All if kind == Kind::Chat => (1..=count).collect(),
                    Reach::All => vec![1],
                    Reach::Last if kind != Kind::Chat && count > 1 => vec![count],
                    Reach::Last => Vec::new(),
                };
                out.extend(times.into_iter().map(|nth| Job {
                    kind,
                    killed,
                    point: point.clone(),
                    nth,
                }));
            }
        }
    }
    out
}

/// Runs the kills, several at a time; each has a place of its own. Panics with what differed.
pub fn run(kinds: &[Kind], reach: Reach) {
    let all = jobs(kinds, reach);
    let at_once: usize = std::env::var("SB_BACK1_JOBS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(4);
    // A part of the jobs: `SB_BACK1_PART=2/4`.
    let (part, parts) = std::env::var("SB_BACK1_PART")
        .ok()
        .and_then(|p| {
            let (a, b) = p.split_once('/')?;
            Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?))
        })
        .unwrap_or((0, 1));
    let all: Vec<Job> = all
        .into_iter()
        .enumerate()
        .filter(|(i, _)| i % parts == part)
        .map(|(_, job)| job)
        .collect();
    println!("{} kills, {at_once} at a time", all.len());
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..at_once {
            scope.spawn(|| {
                let mut worlds: BTreeMap<&'static str, World> = BTreeMap::new();
                loop {
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some(job) = all.get(index) else { break };
                    let key = name(job.kind);
                    let world = worlds.entry(key).or_insert_with(|| prepared(job.kind));
                    let outcome = one(world, job.killed, &job.point, job.nth);
                    let line = format!(
                        "{key} kill {} at {:?} #{}: {}",
                        job.killed.name(),
                        job.point,
                        job.nth,
                        match &outcome {
                            Outcome::Same => "same".to_owned(),
                            Outcome::NotReached => "not reached".to_owned(),
                            Outcome::BothStuck(why) => format!("BOTH STUCK {why}"),
                            Outcome::Differs(d) => format!("DIFFERS\n      {}", d.join("\n      ")),
                            Outcome::Failed(e) =>
                                format!("FAILED {}", e.chars().take(900).collect::<String>()),
                        }
                    );
                    if !matches!(outcome, Outcome::Same)
                        || std::env::var_os("SB_BACK1_EACH").is_some()
                    {
                        println!("{line}");
                    }
                    results.lock().unwrap().push(outcome);
                }
            });
        }
    });
    let results = results.into_inner().unwrap();
    let count = |f: fn(&Outcome) -> bool| results.iter().filter(|o| f(o)).count();
    let same = count(|o| matches!(o, Outcome::Same));
    let unreached = count(|o| matches!(o, Outcome::NotReached));
    let differs = count(|o| matches!(o, Outcome::Differs(_)));
    let failed = count(|o| matches!(o, Outcome::Failed(_)));
    let stuck = count(|o| matches!(o, Outcome::BothStuck(_)));
    println!(
        "kills: {} run, {same} the same, {unreached} not reached, {differs} differ, {failed} failed, {stuck} stuck in both",
        results.len()
    );
    // A point of a run that did not come again in the next one, or that neither engine goes on
    // from, is no proof either way: a sweep with many of them proves nothing.
    assert!(differs == 0 && failed == 0 && (unreached + stuck) * 10 <= results.len());
}

fn name(kind: Kind) -> &'static str {
    match kind {
        Kind::Chat => "chat",
        Kind::Written => "written",
        Kind::Project => "project",
        Kind::Cancel => "cancel",
        Kind::Delegation => "delegation",
    }
}

/// The kinds of `SB_BACK1_KINDS`, or all.
pub fn asked_kinds() -> Vec<Kind> {
    match std::env::var("SB_BACK1_KINDS") {
        Ok(names) => KINDS
            .into_iter()
            .filter(|k| names.split(',').any(|n| n == name(*k)))
            .collect(),
        Err(_) => KINDS.to_vec(),
    }
}
