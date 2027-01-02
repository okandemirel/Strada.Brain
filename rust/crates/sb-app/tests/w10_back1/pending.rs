//! A budget wait, an approval, a campaign revival and a cron trigger that are pending when the
//! daemon is stopped: the next engine finds them in the stores, fires each once, and the first
//! one, started again, fires none again.
//!
//! The rows are written into the stores the first daemon made, as it would have left them.

use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sb_js::Regex;
use sb_js::json::Value;

use super::common::Engine;
use super::daemons::{Place, Process};
use super::script::Web;
use super::world::free_port;

const BUDGET: &str = "Polish the budget-wait widget.";
const REVIVAL: &str = "A tiny revived maze game.";
const CRON: &str = "Report the cron marker.";

/// `BUDGET_WAIT_MARKER` of `src/tasks/budget-wait.ts`.
const MARKER: &str = "(the budget window re-opens on its own)";

/// The keep-alive is re-armed 90 s after boot and a campaign revival fires 120 s after it at the
/// earliest.
const LONGEST: Duration = Duration::from_secs(200);

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as f64
}

fn text(value: &str) -> Value {
    Value::from(value)
}

fn rows(place: &Place, file: &str, sql: &str, params: &[Value]) -> Vec<sb_js::json::Object> {
    let database = sb_sqlite::open_database(&format!("{}/home/memory/{file}", place.root)).unwrap();
    sb_sqlite::all(&database, sql, params).unwrap()
}

fn write(place: &Place, file: &str, sql: &str, params: &[Value]) {
    let database = sb_sqlite::open_database(&format!("{}/home/memory/{file}", place.root)).unwrap();
    assert!(sb_sqlite::run(&database, sql, params).unwrap() > 0, "{sql}");
}

fn trigger(place: &Place, minutes_ago: u64) {
    let due = (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - minutes_ago * 60)
        % 86_400;
    let (hour, minute) = (due / 3600, due % 3600 / 60);
    let file = format!(
        "# Heartbeat\n\n## Triggers\n\n### back1 cron\n- type: cron\n- cron: {minute} {hour} * * *\n- action: {CRON}\n"
    );
    // The default `./HEARTBEAT.md`, in the folder a daemon runs from.
    let folder = format!("{}/home/.strada", place.root);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(format!("{folder}/HEARTBEAT.md"), file).unwrap();
}

fn daemon_place() -> Place {
    let mut place = Place::new();
    place.set("STRADA_DAEMON_INTERVAL_MS", "10000");
    place.set("STRADA_DAEMON_TIMEZONE", "UTC");
    place
}

fn daemon(place: &Place, engine: Engine, web: u16) -> Process {
    let args = ["start", "--channel", "web", "--daemon"];
    let mut daemon = Process::spawn(place.command(engine, "project", web, &args));
    daemon.up(web);
    daemon
}

fn stop(mut daemon: Process) {
    daemon.signal("-TERM");
    assert_eq!(daemon.end(), Some(0), "{}", daemon.stderr());
}

/// The first daemon makes the stores with one answered message, then the four are left pending.
fn leave_pending(place: &Place, engine: Engine) {
    // Not due for hours: the first daemon does not fire it.
    trigger(place, 20 * 60);
    let web = free_port();
    let mut first = daemon(place, engine, web);
    let mut client = Web::connect(web);
    client.say_and_wait(BUDGET, &mut first);
    first.quiet(Duration::from_secs(3));
    stop(first);

    let now = now_ms();
    let hour = 3_600_000.0;
    // A mission parked on the budget window.
    write(
        place,
        "tasks.db",
        "UPDATE tasks SET status = 'blocked', result = ?, updated_at = ?, completed_at = NULL \
         WHERE prompt = ?",
        &[
            text(&format!("Mission parked on the budget window. {MARKER}")),
            Value::Number(now - hour),
            text(BUDGET),
        ],
    );
    // An approval nobody decided, past its time, and one that can still be given.
    for (id, expires) in [
        ("back1-approval", now - 1000.0),
        ("back1-waiting", now + 24.0 * hour),
    ] {
        write(
            place,
            "daemon.db",
            "INSERT INTO approval_queue (id, tool_name, params, trigger_name, status, created_at, \
             expires_at) VALUES (?, 'shell_exec', '{\"command\":\"true\"}', NULL, \
             'pending', ?, ?)",
            &[text(id), Value::Number(now - hour), Value::Number(expires)],
        );
    }
    // A campaign that failed and appointed its own revival, which is due.
    let chat = rows(
        place,
        "tasks.db",
        "SELECT chat_id FROM tasks WHERE prompt = ?",
        &[text(BUDGET)],
    );
    let chat = chat[0].get("chat_id").cloned().unwrap();
    write(
        place,
        "campaigns.db",
        "INSERT INTO campaigns (id, chat_id, channel_type, user_id, project_root, state, \
         idea_text, milestones_json, created_at, updated_at, auto_revive_at) \
         VALUES ('campaign_back1', ?, 'web', 'invented', ?, 'failed', ?, '[]', ?, ?, ?)",
        &[
            chat,
            text(&format!("{}/project", place.root)),
            text(REVIVAL),
            Value::Number(now - 2.0 * hour),
            Value::Number(now - hour),
            Value::Number(now - 1000.0),
        ],
    );
    // A trigger whose time passed while nobody looked.
    trigger(place, 2);
    let state = format!(r#"{{"lastChecked":"{}"}}"#, now - hour);
    write(
        place,
        "daemon.db",
        "INSERT INTO daemon_state (key, value, updated_at) VALUES ('trigger_state:back1-cron', ?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        &[text(&state), Value::Number(now)],
    );
}

/// The parked mission and the appointment that were left pending.
struct Left {
    parked: Value,
    appointment: Value,
}

fn left(place: &Place) -> Left {
    let parked = rows(
        place,
        "tasks.db",
        "SELECT id FROM tasks WHERE prompt = ? AND parent_id IS NULL",
        &[text(BUDGET)],
    );
    let campaign = rows(
        place,
        "campaigns.db",
        "SELECT auto_revive_at FROM campaigns WHERE id = 'campaign_back1'",
        &[],
    );
    Left {
        parked: parked[0].get("id").cloned().unwrap(),
        appointment: campaign[0].get("auto_revive_at").cloned().unwrap(),
    }
}

/// What the stores say each of the four has done: once is 1, and no appointment is left at the
/// time that was stored.
fn fired(place: &Place, left: &Left) -> BTreeMap<&'static str, u64> {
    let one = |file: &str, sql: &str, params: &[Value]| {
        let found = rows(place, file, sql, params);
        match found.first().and_then(|row| row.get("n")) {
            Some(Value::Number(n)) => *n as u64,
            other => panic!("not a count: {other:?}"),
        }
    };
    BTreeMap::from([
        (
            "retries of the parked mission",
            one(
                "tasks.db",
                "SELECT COUNT(*) AS n FROM tasks WHERE parent_id = ?",
                std::slice::from_ref(&left.parked),
            ),
        ),
        (
            "cron tasks",
            one(
                "tasks.db",
                "SELECT COUNT(*) AS n FROM tasks WHERE prompt = ?",
                &[text(CRON)],
            ),
        ),
        (
            "approval expiries",
            one(
                "daemon.db",
                "SELECT COUNT(*) AS n FROM audit_log WHERE decision = 'expired'",
                &[],
            ),
        ),
        (
            "approvals still waiting",
            one(
                "daemon.db",
                "SELECT COUNT(*) AS n FROM approval_queue WHERE id = 'back1-waiting' \
                 AND status = 'pending'",
                &[],
            ),
        ),
        (
            "appointments left at the stored time",
            one(
                "campaigns.db",
                "SELECT COUNT(*) AS n FROM campaigns WHERE auto_revive_at = ?",
                std::slice::from_ref(&left.appointment),
            ),
        ),
    ])
}

fn once() -> BTreeMap<&'static str, u64> {
    BTreeMap::from([
        ("retries of the parked mission", 1),
        ("cron tasks", 1),
        ("approval expiries", 1),
        ("approvals still waiting", 1),
        ("appointments left at the stored time", 0),
        ("re-arms on the budget", 1),
        ("campaign revivals", 1),
    ])
}

const REARMED: &str = "Re-arming a mission that stopped on the BUDGET";
const REVIVED: &str = "Campaign self-revival \u{2014}";

fn with_log(mut found: BTreeMap<&'static str, u64>, log: &str) -> BTreeMap<&'static str, u64> {
    let lines = |what: &str| log.lines().filter(|l| l.contains(what)).count() as u64;
    found.insert("re-arms on the budget", lines(REARMED));
    found.insert("campaign revivals", lines(REVIVED));
    found
}

/// Runs one change of engine and the change back: what fired after the first, and what the
/// second adds.
fn change(from: Engine, to: Engine) -> (BTreeMap<&'static str, u64>, Vec<String>) {
    let place = daemon_place();
    leave_pending(&place, from);
    let pending = left(&place);
    let before = fired(&place, &pending);
    assert!(
        before["cron tasks"] == 0 && before["retries of the parked mission"] == 0,
        "fired before the change: {before:?}"
    );

    let web = free_port();
    let mut next = daemon(&place, to, web);
    let started = Instant::now();
    while with_log(fired(&place, &pending), &next.stdout()) != once() && started.elapsed() < LONGEST
    {
        assert!(next.ended().is_none(), "{}", next.stderr());
        std::thread::sleep(Duration::from_secs(1));
    }
    next.quiet(Duration::from_secs(3));
    let after = with_log(fired(&place, &pending), &next.stdout());
    stop(next);

    // The change back, for as long as the latest of the four took to come: what the other engine
    // fired is not fired again.
    let web = free_port();
    let mut third = daemon(&place, from, web);
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(150) {
        assert!(third.ended().is_none(), "{}", third.stderr());
        std::thread::sleep(Duration::from_secs(1));
    }
    let output = third.stdout();
    let mut more = Vec::new();
    for (name, count) in fired(&place, &pending) {
        if count != after[name] {
            more.push(format!("{name}: {} then {count}", after[name]));
        }
    }
    // Nor are the parked mission and the campaign taken up a second time.
    let parked = match &pending.parked {
        Value::String(id) => id.to_string_lossy(),
        other => panic!("not an id: {other:?}"),
    };
    more.extend(
        output
            .lines()
            .filter(|l| l.contains(REARMED) && l.contains(&parked) || l.contains(REVIVED))
            .map(str::to_owned),
    );
    stop(third);
    (after, more)
}

/// A log line without its time and ids.
fn unnamed(line: &str) -> String {
    let mut named = Regex::new(r"^\S+ \S+ |task_[0-9a-f]+", "g").unwrap();
    named.replace_with(line, |_| String::new()).unwrap()
}

pub fn all() {
    use Engine::{Node, Rust};
    // The original against itself is among them; the four run side by side.
    let pairs = [(Node, Node), (Node, Rust), (Rust, Node), (Rust, Rust)];
    let found: Vec<_> = std::thread::scope(|scope| {
        let runs: Vec<_> = pairs
            .iter()
            .map(|&(from, to)| scope.spawn(move || change(from, to)))
            .collect();
        runs.into_iter().map(|r| r.join()).collect()
    });
    let mut wrong = Vec::new();
    // What the original does with a third start of its own: the parked row keeps its marker,
    // so a later boot says it re-arms it again.
    let mut reference: Option<Vec<String>> = None;
    for ((from, to), result) in pairs.iter().copied().zip(found) {
        let Ok((after, again)) = result else {
            wrong.push(format!("{from:?} to {to:?} did not finish"));
            continue;
        };
        let again: Vec<String> = again.iter().map(|line| unnamed(line)).collect();
        println!("pending {from:?} to {to:?}: {after:?}, the change back adds {again:?}");
        if after != once() {
            wrong.push(format!("{from:?} to {to:?}: {after:?}"));
        }
        match &reference {
            None => reference = Some(again),
            Some(expected) if *expected != again => {
                wrong.push(format!(
                    "{from:?} to {to:?}: the change back adds {again:?}, the original {expected:?}"
                ));
            }
            Some(_) => {}
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
