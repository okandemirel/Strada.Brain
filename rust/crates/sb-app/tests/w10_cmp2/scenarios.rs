//! The scenarios, and the comparison of what the two daemons did in them.

use sb_replay::shadow::{Bench, Effects, Seed, ShadowError, Side};

use super::sink::{self, Shared};
use super::stage::{HOUR, Life, MINUTE, Record, Stage, T0, at};
use super::{expected, home, normal, stage, world};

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
fn timers(side: Side, bench: &Bench, web: u16, restart: bool) -> Record {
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
        life.step("two messages")
    };
    if restart {
        done(stage.life(setup));
    }
    let rest = |stage: &mut Stage<'_>| {
        stage.life(|life| {
            if !restart {
                setup(life)?;
            } else {
                life.open()?;
                life.step("boot")?;
                life.say("Are you still there?", "m3", "Recorded reply.")?;
                life.step("a message after the restart")?;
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

const CACHE: &str = "the cache writes its entries in the order concurrent embeddings end: two runs \
                     of the original differ here";
const LAUNCHER: &str = "W10-CMP1: the port is started through its launcher, the original without";

/// Everything that may differ, each standing for one line: what the first comparison names and
/// what this one meets.
fn expectations(lives: &[&'static str]) -> Vec<expected::Expected> {
    let mut all = expected::all();
    // The index of this home holds more vectors than the first comparison's.
    all.retain(|(section, part, _)| {
        !(section.ends_with("hnsw.index") && part.contains("96 bytes"))
    });
    all.extend([
        (
            "home/memory/agentdb/hnsw/hnsw.index",
            "only original: ",
            "W4-RET1: the port has the one exact vector index",
        ),
        (
            "home/memory/cache/embedding-cache.bin",
            "only original",
            CACHE,
        ),
        ("home/memory/cache/embedding-cache.bin", "only port", CACHE),
    ]);
    for section in lives {
        let section: &'static str = section;
        all.extend([
            (section, "only port: npm --version", LAUNCHER),
            (section, "only port: npm run bootstrap", LAUNCHER),
        ]);
    }
    all
}

type Scenario = fn(Side, &Bench, u16, bool) -> Record;

const SCENARIOS: &[(&str, Scenario, bool)] = &[
    ("timers", timers, false),
    ("timers_restarted", timers, true),
];

pub fn run(args: &[String]) {
    for (name, scenario, restart) in SCENARIOS {
        if !args.is_empty() && !args.iter().any(|a| name.contains(a.as_str())) {
            continue;
        }
        compare(name, *scenario, *restart);
    }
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

/// What of a line is measured, beyond the rules of the first comparison.
fn measured(line: &str) -> String {
    let mut time = sb_js::Regex::new(r"Time since last mutation: \d+m?s", "g").unwrap();
    let line = time
        .replace_with(line, |_| "Time since last mutation: <measured>".to_owned())
        .unwrap();
    // A score decayed by the milliseconds that really passed.
    let line = rounded(&line, r#""importanceScore":(\d+\.\d+)"#, 3);
    // The same length as the body, which is compared whole.
    let line = rounded(&line, r#"\("content-length", "(\d+)"\)"#, 0);
    let mut length = sb_js::Regex::new(r#"(?<=\("content-length", ")\d+"#, "g").unwrap();
    let line = length
        .replace_with(&line, |_| "<length>".to_owned())
        .unwrap();
    // The process that holds the budget.
    let mut holder = sb_js::Regex::new(r"(?<=^'vm' \| )\d+", "g").unwrap();
    let line = holder.replace_with(&line, |_| "<pid>".to_owned()).unwrap();
    // W4-RET1: the port's exact index scores in doubles, hnswlib in floats, which hold six
    // places.
    let line = rounded(&line, r#""avgSimilarity":(\d+\.\d+)"#, 5);
    rounded(
        &line,
        r#"\| '\["<uuid [^\]]*\]' \| (\d+\.\d+) \| 'invented-model'"#,
        5,
    )
}

fn sections(record: &Record, bench: &Bench, web: u16) -> Vec<(String, Vec<String>)> {
    let mut out = record.steps.clone();
    out.extend(
        normal::sections(&record.effects, &[], stage::places(bench, web))
            .into_iter()
            .filter(|(name, _)| !name.starts_with("home/calls.log")),
    );
    for (_, lines) in &mut out {
        for line in lines {
            *line = measured(line);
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

fn compare(name: &str, scenario: Scenario, restart: bool) {
    let plan = Shared::default();
    let web = world::free_port();
    // One place for both, one after the other.
    let bench = bench(&plan);
    let run = |side: Side| {
        *plan.lock().unwrap() = sink::Plan::default();
        let record = scenario(side, &bench, web, restart);
        sections(&record, &bench, web)
    };
    let first = run(stage::original(&bench));
    // The original against itself: what differs there is no difference of the port.
    let second = run(if std::env::var_os("SB_CMP2_SELF").is_some() {
        stage::original(&bench)
    } else {
        stage::port_side()
    });
    let report = normal::report(&first, &second);
    let lives: &[&'static str] = if restart {
        &["life 1 boot: calls", "life 2 boot: calls"]
    } else {
        &["life 1 boot: calls"]
    };
    // Of the original against itself only what hangs on its own races is expected.
    let expected = if std::env::var_os("SB_CMP2_SELF").is_some() {
        expectations(&[])
            .into_iter()
            .filter(|(_, _, why)| *why == CACHE)
            .collect()
    } else {
        let mut all = expectations(lives);
        let logs: &[&'static str] = if restart {
            &[
                "life 1 boot: lines of strada-brain.log",
                "life 2 boot: lines of strada-brain.log",
            ]
        } else {
            &["life 1 boot: lines of strada-brain.log"]
        };
        all.extend(
            logs.iter()
                .map(|s| (*s, "Preparing Strada build", LAUNCHER)),
        );
        all
    };
    let report = normal::against(report, &expected);
    if let Ok(out) = std::env::var("SB_CMP2_REPORT") {
        let out = format!("{out}.{name}");
        std::fs::write(&out, report.join("\n")).unwrap();
        std::fs::write(format!("{out}.original"), normal::written(&first)).unwrap();
        std::fs::write(format!("{out}.port"), normal::written(&second)).unwrap();
    }
    assert!(
        report.is_empty(),
        "{name}: {} differences:\n{}",
        report.len(),
        report.join("\n")
    );
    let _ = (HOUR, MINUTE, T0);
}
