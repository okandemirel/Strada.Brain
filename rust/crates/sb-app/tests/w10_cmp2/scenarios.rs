//! The scenarios, and the comparison of what the two daemons did in them.

use std::sync::atomic::{AtomicU64, Ordering};

use sb_replay::shadow::{Bench, Effects, Seed, ShadowError, Side};

use super::sink::{self, Shared};
use super::stage::{HOUR, Life, MINUTE, Record, Stage, T0, at};
use super::{expected, home, normal, recorded, stage, times, world};

/// What lies between the arming and the time.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// The script stops just before the time and just after it.
    Near,
    /// The same, in a life after the one that armed.
    Restarted,
    /// One leap of nine days.
    Far,
    /// The wall clock alone leaps nine days, as on a machine that slept; the timers that are
    /// left then run out (W12-CMP4).
    Slept,
}

impl Way {
    fn leaps(self) -> bool {
        matches!(self, Way::Far | Way::Slept)
    }
}

const FAR: (&str, u64) = ("nine days at once", at(9 * 24, 0));

/// A campaign row of `state`, one sprint in it.
fn campaign(id: &str, state: &str, revive_at: Option<u64>) -> String {
    let written = T0 + SKEW.load(Ordering::SeqCst);
    let revive = revive_at.map_or("NULL".to_owned(), |at| at.to_string());
    let status = if state == "failed" {
        "failed"
    } else {
        "pending"
    };
    format!(
        "INSERT INTO campaigns (id, chat_id, channel_type, user_id, project_root, state, \
         idea_text, gdd_text, milestones_json, current_milestone, created_at, updated_at, \
         last_error, auto_revive_at) VALUES ('{id}', 'chat-invented', 'web', 'user-invented', \
         '<root>/project', '{state}', 'A bell tower.', '# Bell\n\nOne bell that rings.', \
         '[{{\"id\":\"m1\",\"title\":\"Ring the bell\",\"prompt\":\"Add a bell script \
         under Assets.\",\"status\":\"{status}\",\"attempts\":1}}]', 0, {T0}, {written}, \
         'Sprint 1 ran out of attempts.', {revive})"
    )
}

/// The approval gate of a campaign's design: 72 hours.
fn gate(side: Side, bench: &Bench, web: u16, plan: &Shared, way: Way) -> Record {
    seeded(
        side,
        bench,
        web,
        plan,
        way,
        &campaign("cmp-invented-gate", "awaiting-approval", None),
        &[
            ("before the gate expires", at(71, 50)),
            ("the gate expired", at(72, 5)),
        ],
    )
}

/// A failed campaign with an appointment to come back: after a boot, two minutes on.
fn revival(side: Side, bench: &Bench, web: u16, plan: &Shared, way: Way) -> Record {
    let row = campaign("cmp-invented-revival", "failed", Some(at(0, 30)));
    seeded(side, bench, web, plan, way, &row, &[])
}

/// A life that makes the stores, the row, and lives that read it at their boot.
fn seeded(
    side: Side,
    bench: &Bench,
    web: u16,
    _plan: &Shared,
    way: Way,
    row: &str,
    times: &[(&str, u64)],
) -> Record {
    let input = home::input(bench, web, &[]);
    let mut stage = Stage::new(bench, side, input, web);
    done(stage.life(|life| {
        life.open()?;
        life.step("boot")?;
        life.sql("campaigns.db", row)?;
        Ok(())
    }));
    let arm = |life: &mut Life<'_, '_, '_>| -> Result<(), ShadowError> {
        life.open()?;
        life.step("armed")
    };
    if way == Way::Restarted {
        done(stage.life(arm));
    }
    let effects = done(stage.life(|life| {
        arm(life)?;
        if way.leaps() {
            return leap(life, way);
        }
        if times.is_empty() {
            life.after(100_000)?;
            life.step("before the appointment")?;
            life.after(140_000)?;
            life.step("the appointment")?;
            // The sprint it started is then far past its time box.
            life.to(at(11, 0))?;
            life.step("the time box")?;
        }
        for (name, time) in times {
            life.to(*time)?;
            life.step(name)?;
        }
        Ok(())
    }));
    stage.finish(effects)
}

fn leap(life: &mut Life<'_, '_, '_>, way: Way) -> Result<(), ShadowError> {
    if way == Way::Slept {
        life.sleep_to(FAR.1)?;
        life.step("woke nine days later")?;
        // The timers armed before the sleep have what was left of them to run.
        for (name, later) in [
            ("a little later", 70_000),
            ("six minutes later", 6 * MINUTE),
        ] {
            let now = life.time();
            life.to(now + later)?;
            life.step(name)?;
        }
        return Ok(());
    }
    life.to(FAR.1)?;
    life.step(FAR.0)
}

/// A task parked on the day's budget, which is free again at 07:00.
fn budget(side: Side, bench: &Bench, web: u16, _plan: &Shared, way: Way) -> Record {
    let input = home::input(bench, web, &[("STRADA_BUDGET_DAILY_USD", "1")]);
    let mut stage = Stage::new(bench, side, input, web);
    let park = |life: &mut Life<'_, '_, '_>| -> Result<(), ShadowError> {
        life.open()?;
        life.step("boot")?;
        let spent = T0 - 23 * HOUR;
        life.sql(
            "daemon.db",
            &format!(
                "INSERT INTO budget_entries (cost_usd, model, tokens_in, tokens_out, \
                 trigger_name, timestamp) VALUES (1.5, 'invented-model', 1, 1, NULL, {spent})"
            ),
        )?;
        life.say("What does this project hold?", "m1", "budget")?;
        life.step("parked")
    };
    if way == Way::Restarted {
        done(stage.life(park));
    }
    let effects = done(stage.life(|life| {
        if way == Way::Restarted {
            life.open()?;
            life.step("boot")?;
        } else {
            park(life)?;
        }
        if way.leaps() {
            return leap(life, way);
        }
        for (name, time) in [
            ("before the window", at(0, 55)),
            ("the window is free", at(1, 5)),
        ] {
            life.to(time)?;
            life.step(name)?;
        }
        Ok(())
    }));
    stage.finish(effects)
}

/// A provider that fails: the task is tried again 30 s later.
fn retry(side: Side, bench: &Bench, web: u16, plan: &Shared, way: Way) -> Record {
    let input = home::input(bench, web, &[]);
    let mut stage = Stage::new(bench, side, input, web);
    let fail = |life: &mut Life<'_, '_, '_>| -> Result<(), ShadowError> {
        life.open()?;
        life.step("boot")?;
        plan.lock().unwrap().fail = 100;
        let web = life.web.as_mut().expect("opened");
        web.say(&"What does this project hold?".into(), "m1", life.running)?;
        life.rest()?;
        life.step("the provider fails")?;
        for seconds in [35, 70, 105] {
            let now = life.time();
            life.to(now + seconds * 1000)?;
            life.step("later, still failing")?;
        }
        plan.lock().unwrap().fail = 0;
        life.step("failed")
    };
    if way == Way::Restarted {
        done(stage.life(fail));
    }
    let effects = done(stage.life(|life| {
        if way == Way::Restarted {
            life.open()?;
            life.step("boot")?;
            life.after(70_000)?;
            life.step("before the sweep")?;
            // Past the guardian's first check too, which is due two minutes after the boot.
            life.after(150_000)?;
            life.step("the sweep")?;
        } else {
            fail(life)?;
            if way.leaps() {
                return leap(life, way);
            }
            let now = life.time();
            life.to(now + 20_000)?;
            life.step("before the retry")?;
            life.to(now + 500_000)?;
            life.step("the retry")?;
        }
        Ok(())
    }));
    stage.finish(effects)
}

/// A long run that saves a checkpoint as it rolls into its next epoch, held mid-way and left
/// there by a restart, which resumes it 90 s on.
fn resume(side: Side, bench: &Bench, web: u16, plan: &Shared, way: Way) -> Record {
    let input = home::input(bench, web, &[("TASK_BACKGROUND_EPOCH_MAX_ITERATIONS", "2")]);
    let mut stage = Stage::new(bench, side, input, web);
    done(stage.life(|life| {
        life.open()?;
        life.step("boot")?;
        {
            let mut plan = plan.lock().unwrap();
            plan.tool = true;
            plan.hold_after = Some(5);
        }
        let web = life.web.as_mut().expect("opened");
        web.say(&"Survey every folder.".into(), "m1", life.running)?;
        life.running
            .wait_for("the held request", |_| plan.lock().unwrap().held())?;
        life.rest()?;
        life.step("held mid-run")
    }));
    *plan.lock().unwrap() = sink::Plan::default();
    let effects = done(stage.life(|life| {
        life.open()?;
        life.step("boot")?;
        if way.leaps() {
            leap(life, way)?;
        } else {
            life.after(70_000)?;
            life.step("before the sweep")?;
            life.after(100_000)?;
            life.step("the sweep")?;
        }
        // Past the wait the sweep's keep-alive set: the task runs again.
        if way.leaps() {
            let now = life.time();
            life.to(now + 160_000)?;
        } else {
            life.after(160_000)?;
        }
        life.step("the resumed run")?;
        Ok(())
    }));
    stage.finish(effects)
}

/// A provider request that is not answered while the clock leaps: the limit of a silent stream
/// ends it after ten minutes, and the limits of the HTTP client, which count their own ticks,
/// do not before.
fn held(side: Side, bench: &Bench, web: u16, plan: &Shared, _way: Way) -> Record {
    let input = home::input(bench, web, &[]);
    let mut stage = Stage::new(bench, side, input, web);
    let effects = done(stage.life(|life| {
        life.open()?;
        life.step("boot")?;
        {
            let mut plan = plan.lock().unwrap();
            plan.tool = true;
            plan.hold_after = Some(1);
        }
        let web = life.web.as_mut().expect("opened");
        web.say(&"Survey every folder.".into(), "m1", life.running)?;
        life.running
            .wait_for("the held request", |_| plan.lock().unwrap().held())?;
        life.rest()?;
        life.step("held")?;
        *plan.lock().unwrap() = sink::Plan::default();
        for (name, time) in [
            ("before the stream's limit", at(0, 9)),
            ("the stream's limit", at(0, 11)),
        ] {
            life.to(time)?;
            life.step(name)?;
        }
        Ok(())
    }));
    stage.finish(effects)
}

const HEARTBEAT: &str = "# Heartbeat\n\n### Morning check\n- cron: 0 8 * * *\n- action: Count the scripts of the project.\n";

fn bench(plan: &Shared) -> Bench {
    let dump = |file: &str| {
        let connection = sb_sqlite::open_database(file).map_err(|e| e.to_string())?;
        sb_replay::schema::dump(|sql| {
            sb_sqlite::all(&connection, sql, &[])
                .map(|rows| rows.into_iter().map(sb_js::json::Value::Object).collect())
                .map_err(|e| e.to_string())
        })
    };
    Bench::new()
        .unwrap()
        .with_databases(Box::new(dump))
        .with_sink(sink::responder(plan))
        .unwrap()
}

/// The timers a fresh home has: consolidation after an idle time, the cron trigger, the digest,
/// the update check, and a jump over two days.
fn timers(side: Side, bench: &Bench, web: u16, _plan: &Shared, way: Way) -> Record {
    let mut input = home::input(bench, web, &[]);
    input.files.push((
        "home/strada-home/HEARTBEAT.md".to_owned(),
        Seed::text(HEARTBEAT),
    ));
    let mut stage = Stage::new(bench, side, input, web);
    let setup = |life: &mut Life<'_, '_, '_>| -> Result<(), ShadowError> {
        life.open()?;
        life.step("boot")?;
        life.say("What does this project hold?", "m1", "Recorded reply.")?;
        life.say("And which files are scripts?", "m2", "Recorded reply.")?;
        life.step("two messages")?;
        // A request for approval that expires at 08:00.
        let expires = at(2, 0);
        life.sql(
            "daemon.db",
            &format!(
                "INSERT INTO approval_queue (id, tool_name, params, trigger_name, status, \
                 created_at, expires_at) VALUES ('apr-invented-1', 'deploy', '{{}}', NULL, \
                 'pending', {T0}, {expires})"
            ),
        )
    };
    if way == Way::Restarted {
        done(stage.life(setup));
    }
    let rest = |stage: &mut Stage<'_>| {
        stage.life(|life| {
            if way != Way::Restarted {
                setup(life)?;
            } else {
                life.open()?;
                life.step("boot")?;
                life.say("Are you still there?", "m3", "Recorded reply.")?;
                life.step("a message after the restart")?;
            }
            if way.leaps() {
                return leap(life, way);
            }
            for (name, time) in [
                ("age under an hour", at(0, 50)),
                ("age over an hour", at(1, 20)),
                ("before the cron trigger", at(1, 55)),
                ("cron trigger", at(2, 1)),
                ("before the digest", at(2, 55)),
                ("digest", at(3, 1)),
                ("before the update check", at(5, 55)),
                ("update check", at(6, 6)),
                ("two days at once", at(52, 0)),
            ] {
                life.to(time)?;
                life.step(name)?;
            }
            Ok(())
        })
    };
    let effects = done(rest(&mut stage));
    stage.finish(effects)
}

fn done(effects: Result<Effects, ShadowError>) -> Effects {
    effects.unwrap_or_else(|e| panic!("{e}"))
}

const LAUNCHER: &str = "W10-CMP1: the port is started through its launcher, the original without";

/// Everything that may differ, each standing for one line: what the first comparison names and
/// what this one meets.
fn expectations(lives: &[&'static str]) -> Vec<expected::Expected> {
    let mut all = expected::all();
    // The index of this home holds more vectors than the first comparison's.
    all.retain(|(section, part, _)| {
        !(section.ends_with("hnsw.index") && part.contains("96 bytes"))
    });
    all.extend([(
        "home/memory/agentdb/hnsw/hnsw.index",
        "only original: ",
        "W4-RET1: the port has the one exact vector index",
    )]);
    for section in lives {
        let section: &'static str = section;
        all.extend([
            (section, "only port: npm --version", LAUNCHER),
            (section, "only port: npm run bootstrap", LAUNCHER),
        ]);
    }
    all
}

mod heartbeat;

type Scenario = fn(Side, &Bench, u16, &Shared, Way) -> Record;

const SCENARIOS: &[(&str, Scenario, Way)] = &[
    ("timers", timers, Way::Near),
    ("timers_restarted", timers, Way::Restarted),
    ("timers_far", timers, Way::Far),
    ("timers_slept", timers, Way::Slept),
    ("gate", gate, Way::Near),
    ("gate_restarted", gate, Way::Restarted),
    ("gate_far", gate, Way::Far),
    ("gate_slept", gate, Way::Slept),
    ("revival", revival, Way::Near),
    ("revival_restarted", revival, Way::Restarted),
    ("revival_far", revival, Way::Far),
    ("revival_slept", revival, Way::Slept),
    ("budget", budget, Way::Near),
    ("budget_restarted", budget, Way::Restarted),
    ("budget_far", budget, Way::Far),
    ("budget_slept", budget, Way::Slept),
    ("retry", retry, Way::Near),
    ("retry_restarted", retry, Way::Restarted),
    ("retry_far", retry, Way::Far),
    ("retry_slept", retry, Way::Slept),
    ("resume", resume, Way::Restarted),
    ("resume_far", resume, Way::Far),
    ("resume_slept", resume, Way::Slept),
    ("held", held, Way::Near),
    ("heartbeat_before", heartbeat::before, Way::Near),
    ("heartbeat_at", heartbeat::at, Way::Near),
    ("heartbeat_after", heartbeat::after, Way::Near),
];

/// How far the skewed side's approval gate is from the recorded one: one step of the script.
static SKEW: AtomicU64 = AtomicU64::new(0);

pub fn run(args: &[String]) {
    for (name, scenario, way) in SCENARIOS {
        if !args.is_empty() && !args.iter().any(|a| a == name) {
            continue;
        }
        let report = compare(name, *scenario, *way);
        assert!(
            report.is_empty(),
            "{name}: {} differences:\n{}",
            report.len(),
            report.join("\n")
        );
        // `ci/shard.py` ends a program that says nothing for long.
        println!("W10-CMP2 {name}: same");
    }
    if args.is_empty() || args.iter().any(|a| a == "told") {
        told();
    }
}

/// The comparison itself: with the port's approval gate ten minutes later than the original's,
/// the step in which it should have expired differs.
fn told() {
    if std::env::var_os("SB_CMP2_RECORD").is_some() || std::env::var_os("SB_CMP2_SELF").is_some() {
        return;
    }
    SKEW.store(10 * MINUTE, Ordering::SeqCst);
    let report = compare("gate", gate, Way::Near);
    SKEW.store(0, Ordering::SeqCst);
    assert!(
        report
            .iter()
            .any(|line| line.starts_with("[life 2 the gate expired: ")),
        "a timer moved on one side went unseen: {report:?}"
    );
    // And the time itself, which no line shows, is told where it was stored.
    assert!(
        report
            .iter()
            .any(|line| line.starts_with("[life 2 armed: times] memory/campaigns.db campaigns ")),
        "a stored time moved on one side went unseen: {report:?}"
    );
    // The hash of a random token in which the first comparison's rules found a time.
    let hash = measured("'<uuid 2>' | X'D1B29CC11C<epoch-ms>F5CB' | <epoch-ms> | 0");
    assert_eq!(hash, "'<uuid 2>' | <token-hash> | <epoch-ms> | 0");
    // Nor is a chunk whose hash has digits that read as a time.
    assert_eq!(
        measured("'c764eb54c13f4cec07d<epoch-ms>' | 'knowledge/a.md'"),
        "'<chunk-id>' | 'knowledge/a.md'"
    );
    // A slow start is no difference.
    assert_eq!(
        measured(r#""storedInMs":1765000"#),
        measured(r#""storedInMs":1795000"#)
    );
}

/// `pattern`'s first group, a number, written with `places` decimals.
fn rounded(line: &str, pattern: &str, places: usize) -> String {
    let mut found = sb_js::Regex::new(pattern, "g").unwrap();
    found
        .replace_with(line, |at| {
            let whole = at.groups.first().cloned().flatten().unwrap_or_default();
            let part = at.groups.get(1).cloned().flatten().unwrap_or_default();
            let number: f64 = part.parse().unwrap();
            whole.replacen(&part, &format!("{number:.places$}"), 1)
        })
        .unwrap()
}

/// The number of texts a cache of embeddings holds, without the texts, which hold random ids.
fn cache_keys(lines: &mut [String]) {
    for line in lines {
        let Some((size, hex)) = line.split_once(" bytes ") else {
            continue;
        };
        let digit = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
        let bytes: Vec<u8> = hex
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| digit(p[0]) * 16 + digit(p[1]))
            .collect();
        let keys = bytes
            .split(|b| !b.is_ascii_hexdigit())
            .filter(|run| run.len() >= 64)
            .count();
        *line = format!("{size} bytes, {keys} keys");
    }
}

/// What of a line is measured, beyond the rules of the first comparison.
fn measured(line: &str) -> String {
    // What is left of a wait depends on the milliseconds that really passed: to 10 seconds.
    let mut left = sb_js::Regex::new(
        r#"(?<=\\?"(?:backoffMs|waitingOutProviderCooldownMs|waitMs)\\?":)-?\d+"#,
        "g",
    )
    .unwrap();
    let line = left
        .replace_with(line, |at| {
            let ms: f64 = at
                .groups
                .first()
                .cloned()
                .flatten()
                .and_then(|n| n.parse().ok())
                .unwrap();
            format!("~{}0000", (ms / 10_000.0).round())
        })
        .unwrap();
    // The same wait, in the words of its message.
    let mut waiting =
        sb_js::Regex::new(r"(?<=providers transiently cooled; waiting )\d+(?=ms)", "g").unwrap();
    let line = waiting
        .replace_with(&line, |at| {
            let ms: f64 = at
                .groups
                .first()
                .cloned()
                .flatten()
                .and_then(|n| n.parse().ok())
                .unwrap();
            format!("~{}0000", (ms / 10_000.0).round())
        })
        .unwrap();
    // What is left until a stored appointment, half an hour off, counts every real second
    // since the start of the run: to the next five minutes. The appointment itself is among the
    // times of its row.
    let mut stored = sb_js::Regex::new(r#"(?<=\\?"storedInMs\\?":)\d+"#, "g").unwrap();
    let line = stored
        .replace_with(&line, |at| {
            let ms: f64 = at
                .groups
                .first()
                .cloned()
                .flatten()
                .and_then(|n| n.parse().ok())
                .unwrap();
            format!("~{}min", (ms / 300_000.0).ceil() * 5.0)
        })
        .unwrap();
    let line = line.as_str();
    // The segments of a text index hang on the order of its merges; its text is compared.
    let mut segment = sb_js::Regex::new(r"(?<=^\d+ \| )X'[^']+'", "g").unwrap();
    let line = segment
        .replace_with(line, |_| "<fts-segment>".to_owned())
        .unwrap();
    let line = line.as_str();
    // The hash of a random token, in which the rules of the first comparison may find a time.
    let mut token = sb_js::Regex::new(
        r"(?<='<uuid \d+>' \| )X'[0-9A-F]*(?:<epoch-ms>[0-9A-F]*)+'",
        "g",
    )
    .unwrap();
    let line = token
        .replace_with(line, |_| "<token-hash>".to_owned())
        .unwrap();
    let line = line.as_str();
    // The hash a chunk is named with, likewise. Its name stands before the note's.
    let mut chunk = sb_js::Regex::new(
        r"(?<=')[0-9a-f]*(?:<epoch-ms>[0-9a-f]*)+(?=' \| 'knowledge/)",
        "g",
    )
    .unwrap();
    let line = chunk
        .replace_with(line, |_| "<chunk-id>".to_owned())
        .unwrap();
    let line = line.as_str();
    // Durations that were measured.
    let mut took = sb_js::Regex::new(r#"(?<=\\?"(?:elapsed|duration)\\?":)\d+"#, "g").unwrap();
    let line = took.replace_with(line, |_| "<took>".to_owned()).unwrap();
    // The owner of the web instance is numbered by what was met before it.
    let mut owner = sb_js::Regex::new(r"(?<='owner_profile_id' \| '<uuid )\d+", "g").unwrap();
    let line = owner.replace_with(&line, |_| "owner".to_owned()).unwrap();
    // The process that holds a reservation.
    let mut holder =
        sb_js::Regex::new(r"(?<=\| 0\.0 \| )\d+(?= \| '[^'|]*' \| <epoch-ms>)", "g").unwrap();
    let line = holder.replace_with(&line, |_| "<pid>".to_owned()).unwrap();
    let line = line.as_str();
    // A failed plan is filed under the time to the millisecond.
    let mut failure =
        sb_js::Regex::new(r"(?<=decomposition-failures/\d{4}-\d\d-\d\d)T[0-9-]+Z", "g").unwrap();
    let line = failure.replace_with(line, |_| "<time>".to_owned()).unwrap();
    let line = line.as_str();
    // An entry of the project's history, likewise.
    let mut history = sb_js::Regex::new(
        r"(?<=hist_(?:decision|milestone)_)[0-9a-z]{10}_[0-9a-f]{8}",
        "g",
    )
    .unwrap();
    let line = history.replace_with(line, |_| "<id>".to_owned()).unwrap();
    let line = line.as_str();
    // A vault is named by a hash of its folder, which hangs on where the run's files are.
    let mut vault =
        sb_js::Regex::new(r"(?<=(?:generic|knowledge|unity):)[0-9a-f]{8}", "g").unwrap();
    let line = vault
        .replace_with(line, |_| "<path-hash>".to_owned())
        .unwrap();
    let line = line.as_str();
    // The words of the project's folder, which a trajectory keeps.
    let mut folder = sb_js::Regex::new(
        r#"(?<=projectWorldFingerprint\\?":\\?"root )(?:[\w+]+ )*?sb_test_\d+_\d+"#,
        "g",
    )
    .unwrap();
    let line = folder
        .replace_with(line, |_| "<folder>".to_owned())
        .unwrap();
    let line = line.as_str();
    // A goal is named by the time and a random number.
    let mut goal = sb_js::Regex::new(r"(?<=goal_(?:<epoch-ms>|\d{13})_)[0-9a-f]{8}", "g").unwrap();
    let line = goal.replace_with(line, |_| "<goal>".to_owned()).unwrap();
    let line = line.as_str();
    // A file of a tool's failure is named by the time of day to the millisecond.
    let mut file =
        sb_js::Regex::new(r"(?<=tool-failures/\d{4}-\d\d-\d\d/)[0-9]{6}-[0-9]+-", "g").unwrap();
    let line = file.replace_with(line, |_| "<time>-".to_owned()).unwrap();
    let line = line.as_str();
    let mut time = sb_js::Regex::new(r"Time since last mutation: \d+m?s", "g").unwrap();
    let line = time
        .replace_with(line, |_| "Time since last mutation: <measured>".to_owned())
        .unwrap();
    // A score decayed by the milliseconds that really passed.
    let line = rounded(&line, r#""importanceScore":(\d+\.\d+)"#, 3);
    // The length of the body, which is compared whole.
    let mut length = sb_js::Regex::new(r#"(?<=\("content-length", ")\d+"#, "g").unwrap();
    let line = length
        .replace_with(&line, |_| "<length>".to_owned())
        .unwrap();
    // The process that holds the budget.
    let mut holder = sb_js::Regex::new(r"(?<=^'[^'|]*' \| )\d+(?= \| '<uuid)", "g").unwrap();
    let line = holder.replace_with(&line, |_| "<pid>".to_owned()).unwrap();
    // The name of the machine that holds the budget.
    let mut host = sb_js::Regex::new(
        r"'[^'|]*'(?= \| <pid> \| '<uuid)|(?<=\| <pid> \| )'[^'|]*'(?= \| <epoch-ms>)",
        "g",
    )
    .unwrap();
    let line = host.replace_with(&line, |_| "'<host>'".to_owned()).unwrap();
    // The port of the provider's sink, one of the system's.
    let mut port = sb_js::Regex::new(r"(?<=127\.0\.0\.1:)\d{4,5}", "g").unwrap();
    let line = port.replace_with(&line, |_| "<port>".to_owned()).unwrap();
    // A folder of the run that a summary cut short: where it is cut hangs on how long the
    // temporary folder's path is.
    let mut cut = sb_js::Regex::new(r"(?<=anchor: root=)/[^ |]*\.\.\.", "g").unwrap();
    let line = cut.replace_with(&line, |_| "<cut>".to_owned()).unwrap();
    let line = prompt_lengths(&line);
    // W4-RET1: the port's exact index scores in doubles, hnswlib in floats, which hold six
    // places.
    let line = rounded(&line, r#""avgSimilarity":(\d+(?:\.\d+)?)"#, 5);
    rounded(
        &line,
        r#"\| '\["<uuid [^\]]*\]' \| (\d+\.\d+) \| 'invented-model'"#,
        5,
    )
}

/// The lengths of a prompt that names the run's folder, whose path is longer or shorter with the
/// number of the test's process. The prompt itself is compared in the requests.
fn prompt_lengths(line: &str) -> String {
    let mut chars = sb_js::Regex::new(
        r#"(?<="(?:baseChars|contextLayersChars|totalChars|promptChars|turnContextChars)":|## (?:Project/World|Task Execution) Memory=)\d+"#,
        "g",
    )
    .unwrap();
    chars.replace_with(line, |_| "<chars>".to_owned()).unwrap()
}

fn sections(name: &str, record: &Record, bench: &Bench, web: u16) -> Vec<(String, Vec<String>)> {
    let resumed = name.starts_with("resume");
    let mut out = record.steps.clone();
    out.extend(
        normal::sections(&record.effects, &[], stage::places(bench, web))
            .into_iter()
            .filter(|(name, _)| !name.starts_with("home/calls.log")),
    );
    for (name, lines) in &mut out {
        *name = measured(name);
        if name.ends_with("embedding-cache.bin") {
            cache_keys(lines);
        }
        for line in lines {
            *line = measured(line);
        }
    }
    // Rows are sorted again: the ids that decided their order are now one mark.
    for (name, lines) in &mut out {
        if name.contains(" rows ") || name.ends_with(": rows new") || name.ends_with(": rows gone")
        {
            lines.sort();
        }
        // The count of tasks is written by a timer that falls with the resumed run's end: which
        // step sees it differs between two runs of the original. The rows at the end hold it.
        if resumed && (name.ends_with(": rows new") || name.ends_with(": rows gone")) {
            lines.retain(|l| !l.contains("identity_state | 'total_tasks' |"));
        }
        // Its time stands in the column of the identity's times.
        if resumed && name.ends_with(": times") {
            lines.retain(|l| !l.starts_with("memory/identity.db identity_state 2 | "));
        }
    }
    apart(out)
}

/// What the refresh of the model catalogue says is detached from the step that woke it: its
/// lines are compared among themselves, in their order.
fn apart(sections: Vec<(String, Vec<String>)>) -> Vec<(String, Vec<String>)> {
    let refresh = |line: &String| {
        ["LiteLLM fetch", "models.dev fetch", "ModelIntelligence"]
            .iter()
            .any(|part| line.contains(part))
    };
    sections
        .into_iter()
        .flat_map(|(name, lines)| {
            if !name.ends_with("strada-brain.log") && name != "log" {
                return vec![(name, lines)];
            }
            let (detached, own): (Vec<_>, Vec<_>) = lines.into_iter().partition(refresh);
            vec![(format!("{name} (model refresh)"), detached), (name, own)]
        })
        .collect()
}

/// A scheduled task the clock starts runs beside the autonomous reasoning the same tick asks
/// for. Which line comes first hangs on how long the provider takes to answer: the original
/// against itself shows both orders when that one answer takes longer. The lines of the
/// reasoning are compared among themselves, and all others among themselves.
fn beside(sections: Vec<(String, Vec<String>)>) -> Vec<(String, Vec<String>)> {
    let reasoning = |line: &String| {
        line.contains("AgentCore")
            || line.contains("agent-core-reasoning")
            || (line.contains("Provider call") && line.contains(r#""label":"chat""#))
    };
    sections
        .into_iter()
        .flat_map(|(name, lines)| {
            if !name.ends_with("strada-brain.log") && name != "log" {
                return vec![(name, lines)];
            }
            let (theirs, own): (Vec<_>, Vec<_>) = lines.into_iter().partition(reasoning);
            vec![(format!("{name} (reasoning)"), theirs), (name, own)]
        })
        .collect()
}

/// The steps in which a life of the scenario starts, for the launcher's lines.
fn lives(name: &str, restart: bool) -> (&'static [&'static str], &'static [&'static str]) {
    let three = name.starts_with("gate") || name.starts_with("revival");
    let lives = match (three, restart) {
        (true, false) => 2,
        (true, true) => 3,
        (false, false) => 1,
        (false, true) => 2,
    };
    // In a scenario of seeded rows the later lives name their first step `armed`.
    let (calls, logs): (&[&str], &[&str]) = if three {
        (
            &[
                "life 1 boot: calls",
                "life 2 armed: calls",
                "life 3 armed: calls",
            ],
            &[
                "life 1 boot: lines of strada-brain.log",
                "life 2 armed: lines of strada-brain.log",
                "life 3 armed: lines of strada-brain.log",
            ],
        )
    } else {
        (
            &["life 1 boot: calls", "life 2 boot: calls"],
            &[
                "life 1 boot: lines of strada-brain.log",
                "life 2 boot: lines of strada-brain.log",
            ],
        )
    };
    (&calls[..lives], &logs[..lives])
}

/// What the two did differently in one scenario, beyond what is expected.
fn compare(name: &str, scenario: Scenario, way: Way) -> Vec<String> {
    let set = |key: &str| std::env::var_os(key).is_some();
    let (record, itself) = (set("SB_CMP2_RECORD"), set("SB_CMP2_SELF"));
    let plan = Shared::default();
    let web = world::free_port();
    // One place for both, one after the other.
    let bench = bench(&plan);
    let run = |side: Side, skewed: bool| {
        *plan.lock().unwrap() = sink::Plan::default();
        let skew = SKEW.load(Ordering::SeqCst);
        if !skewed {
            SKEW.store(0, Ordering::SeqCst);
        }
        let record = scenario(side, &bench, web, &plan, way);
        SKEW.store(skew, Ordering::SeqCst);
        sections(name, &record, &bench, web)
    };
    let mut first = if record || itself || set("SB_CMP2_LIVE") {
        run(stage::original(&bench), false)
    } else {
        let mut read = recorded::read(name);
        // A recording may hold them as they were.
        for (_, lines) in &mut read {
            for line in lines {
                *line = prompt_lengths(line);
            }
        }
        read
    };
    // The original against itself: what differs there is no difference of the port.
    let mut second = run(
        if record || itself {
            stage::original(&bench)
        } else {
            stage::port_side()
        },
        true,
    );
    let (lives, logs) = lives(name, way == Way::Restarted || name.starts_with("resume"));
    // Of the original against itself nothing is expected.
    let expected = if record || itself {
        Vec::new()
    } else {
        let mut all = expectations(lives);
        all.extend(
            logs.iter()
                .map(|s| (*s, "Preparing Strada build", LAUNCHER)),
        );
        all
    };
    let recording = record.then(|| first.clone());
    if name.starts_with("timers") {
        (first, second) = (beside(first), beside(second));
    }
    let (a, b) = (times::take(&mut first), times::take(&mut second));
    let mut report = normal::against(normal::report(&first, &second), &expected);
    report.extend(times::report(&a, &b));
    if let Ok(out) = std::env::var("SB_CMP2_REPORT") {
        let out = format!("{out}.{name}");
        std::fs::write(&out, report.join("\n")).unwrap();
        for (side, all, times) in [("original", &first, &a), ("port", &second, &b)] {
            let text = normal::written(all) + &normal::written(times);
            std::fs::write(format!("{out}.{side}"), text).unwrap();
        }
    }
    if let Some(sections) = recording
        && report.is_empty()
    {
        recorded::write(name, &sections);
    }
    report
}
