//! `metrics/metrics-cli.test.ts` and `skills/skill-cli.test.ts`.

use sb_app::metrics::metrics_cli::{MetricsWindow, format_metrics_table};
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::skills::World;
use sb_extensions::skills::trust::policy::assess_workspace_skill_trust;
use sb_js::Regex;
use sb_js::json::Value;
use sb_records::metrics::metrics_types::{
    LifecycleData, LifecycleStatusCounts, LifecycleWeeklyTrend, MetricsAggregation,
};
use sb_sqlite::Db;

use crate::w10_cli1_cases::*;
use crate::w10_cli1_world::observe;

fn matches(text: &str, pattern: &str) -> bool {
    Regex::new(pattern, "").unwrap().test(text).unwrap()
}

/// The CLI prints the folder as `path.resolve` gives it.
fn approved_line() -> String {
    let project = sb_js::path::join(&["<home>", "work", "project"]);
    format!("approved for {project}")
}

fn table(agg: &MetricsAggregation) -> String {
    format_metrics_table(agg, &MetricsWindow::all_time()).unwrap()
}

fn mock() -> MetricsAggregation {
    MetricsAggregation {
        total_tasks: 42.0,
        success_count: 36.0,
        failure_count: 3.0,
        partial_count: 3.0,
        completion_rate: 0.857,
        avg_iterations: 4.2,
        avg_tool_calls: 8.7,
        tasks_with_instincts: 26.0,
        instinct_reuse_pct: 61.9,
        avg_instincts_per_informed_task: 2.3,
        lifecycle: None,
    }
}

fn contains(output: &str, parts: &[&str]) {
    for part in parts {
        assert!(output.contains(part), "{part}: {output}");
    }
}

#[test]
fn formats_an_aggregation_into_a_table() {
    contains(
        &table(&mock()),
        &[
            "Agent Performance Metrics",
            "Total Tasks:",
            "42",
            "Completion Rate:",
            "85.7%",
            "Success:",
            "36",
            "Failure:",
            "3",
            "Partial:",
            "Avg Iterations:",
            "4.2",
            "Avg Tool Calls:",
            "8.7",
            "Instinct Reuse:",
            "61.9%",
            "Avg Instincts/Task:",
            "2.3",
        ],
    );
}

#[test]
fn handles_zero_tasks() {
    let zero = MetricsAggregation {
        total_tasks: 0.0,
        success_count: 0.0,
        failure_count: 0.0,
        partial_count: 0.0,
        completion_rate: 0.0,
        avg_iterations: 0.0,
        avg_tool_calls: 0.0,
        tasks_with_instincts: 0.0,
        instinct_reuse_pct: 0.0,
        avg_instincts_per_informed_task: 0.0,
        lifecycle: None,
    };
    let output = table(&zero);
    contains(&output, &["Total Tasks:", "0", "0.0%"]);
    assert!(!output.contains("NaN") && !output.contains("undefined"));
}

#[test]
fn handles_a_completion_rate_of_one_hundred_percent() {
    let perfect = MetricsAggregation {
        total_tasks: 10.0,
        success_count: 10.0,
        completion_rate: 1.0,
        ..mock()
    };
    contains(&table(&perfect), &["100.0%", "10"]);
}

fn with_lifecycle() -> MetricsAggregation {
    MetricsAggregation {
        lifecycle: Some(LifecycleData {
            status_counts: LifecycleStatusCounts {
                permanent: 5.0,
                active: 23.0,
                cooling: 3.0,
                proposed: 8.0,
                deprecated: 2.0,
            },
            weekly_trends: vec![LifecycleWeeklyTrend {
                week_start: sb_rt::date_now(),
                promoted: 2.0,
                deprecated: 1.0,
                cooling_started: 0.0,
                cooling_recovered: 0.0,
            }],
        }),
        ..mock()
    }
}

#[test]
fn includes_the_instinct_library_health_section() {
    contains(
        &table(&with_lifecycle()),
        &[
            "Instinct Library Health",
            "Permanent:",
            "5",
            "Active:",
            "23",
            "Cooling:",
            "3",
            "Proposed:",
            "8",
            "Deprecated:",
            "2",
        ],
    );
}

#[test]
fn includes_the_weekly_trends_line() {
    contains(
        &table(&with_lifecycle()),
        &["This week:", "2 promoted", "1 deprecated"],
    );
}

#[test]
fn shows_no_lifecycle_section_without_lifecycle_data() {
    let output = table(&mock());
    assert!(!output.contains("Instinct Library Health") && !output.contains("Permanent:"));
}

/// `strada metrics <argv>` over 9 failures 100 days old and 1 success 1 day old.
fn since(argv: &[&str]) -> Ran {
    let row = |id: &str, status: &str, days: u32| {
        format!(
            "INSERT INTO task_metrics (id, session_id, task_type, task_description, completion_status, paor_iterations, tool_call_count, instinct_ids, instinct_count, started_at, completed_at, duration_ms) VALUES ('{id}', 's', 'background', 't', '{status}', 1, 1, '[]', 0, {{NOW-{days}d}}, {{NOW-{days}d}}, 1000)"
        )
    };
    let mut seed: Vec<Value> = (0..9)
        .map(|i| row(&format!("metric_old_{i}"), "failure", 100).into())
        .collect();
    seed.push(row("metric_new", "success", 1).into());
    let mut full = vec!["metrics"];
    full.extend(argv);
    command(&full, &[("seed", seed.into())])
}

#[test]
fn since_refuses_an_unparseable_window_naming_it() {
    let ran = since(&["--since", "1w"]);
    assert_eq!(ran.code, 1.0);
    contains(&ran.stderr, &["\"1w\"", "7d"]);
    assert!(!ran.stdout.contains("Agent Performance Metrics"));
    assert!(!ran.stdout.contains("Total Tasks"));
}

#[test]
fn since_prints_the_window_it_measured() {
    let scoped = since(&["--since", "7d"]).stdout;
    assert!(
        matches(&scoped, r"Window:\s+last 7d \(since \d{4}-\d{2}-\d{2}T"),
        "{scoped}"
    );
    assert!(matches(&scoped, r"Total Tasks:\s+1\b"), "{scoped}");
    let unscoped = since(&[]).stdout;
    assert!(matches(&unscoped, r"Window:\s+all time"), "{unscoped}");
    assert!(matches(&unscoped, r"Total Tasks:\s+10\b"), "{unscoped}");
    let parsed = json(&since(&["--since", "7d", "--json"]).stdout);
    let window = parsed.get("window").unwrap();
    assert_eq!(
        parsed.get("totalTasks").and_then(Value::as_number),
        Some(1.0)
    );
    assert_eq!(window.get("label"), Some(&Value::from("last 7d")));
    assert!(window.get("since").and_then(Value::as_number).is_some());
}

#[test]
fn since_accepts_a_window_older_than_the_epoch_and_says_it_was_clamped() {
    let ran = since(&["--since", "30000d"]);
    assert!(
        matches(
            &ran.stdout,
            r"Window:\s+last 30000d \(clamped to the epoch\)"
        ),
        "{}",
        ran.stdout
    );
    assert!(matches(&ran.stdout, r"Total Tasks:\s+10\b"));
    assert!(!ran.stderr.contains("Unrecognized"));
    let parsed = json(&since(&["--since", "30000d", "--json"]).stdout);
    let window = parsed.get("window").unwrap();
    assert_eq!(window.get("since").and_then(Value::as_number), Some(0.0));
    assert_eq!(
        window.get("label"),
        Some(&Value::from("last 30000d (clamped to the epoch)"))
    );
}

fn files(table: &[(&str, &str)]) -> Value {
    let mut files = sb_js::json::Object::new();
    for (path, content) in table {
        files.insert(*path, Value::from(*content));
    }
    Value::Object(files)
}

/// A managed skill whose `requires` holds a scalar where a list belongs.
fn scalar_requirements(argv: &[&str]) -> Ran {
    let skill = "---\nname: scalar-reqs\nversion: 1.0.0\ndescription: d\nrequires:\n  bins: gh\n  env: API_TOKEN\n---\nbody\n";
    let mut full = vec!["skill"];
    full.extend(argv);
    command(
        &full,
        &[(
            "files",
            files(&[(".strada/skills/scalar-reqs/SKILL.md", skill)]),
        )],
    )
}

#[test]
fn list_keeps_listing_and_shows_the_malformed_skill_as_gated() {
    let rows = json(&scalar_requirements(&["list", "--json"]).stdout);
    let rows = rows.as_array().unwrap();
    let said = |row: &Value, key: &str| {
        row.get(key)
            .and_then(Value::as_str)
            .map(sb_js::JsString::to_string_lossy)
            .unwrap_or_default()
    };
    let bad = rows
        .iter()
        .find(|r| said(r, "name") == "scalar-reqs")
        .unwrap();
    assert_eq!(said(bad, "status"), "gated");
    contains(
        &said(bad, "gateReason"),
        &[
            "requires.bins must be an array of strings",
            "requires.env must be an array of strings",
        ],
    );
    assert!(rows.iter().any(|r| said(r, "tier") == "bundled"));
}

#[test]
fn info_prints_the_malformed_skill() {
    let ran = scalar_requirements(&["info", "scalar-reqs"]);
    contains(&ran.stdout, &["Gates: FAILED", "Requires bins: \"gh\""]);
}

const DEMO: &str = "---\nname: demo\nversion: 1.0.0\ndescription: d\n---\nbody\n";
const INDEX: &str = "export const tools = [];";

/// `strada skill <argv>` started in `<home>/<launched>`, with a workspace skill in
/// `<home>/work/project` and a managed one of the same name; then whether the workspace one is
/// trusted, and the trust database.
fn trust(argv: &[&str], launched: &str, before: &[&[&str]]) -> (Ran, bool) {
    let files = files(&[
        ("work/project/skills/demo/SKILL.md", DEMO),
        ("work/project/skills/demo/index.js", INDEX),
        (".strada/skills/demo/SKILL.md", DEMO),
        (".strada/skills/demo/index.js", INDEX),
    ]);
    let mut env = sb_js::json::Object::new();
    env.insert(
        "STRADA_LAUNCH_CWD",
        Value::from(format!("<home>/{launched}")),
    );
    let mut full = vec!["skill"];
    full.extend(argv);
    let mut more = vec![
        ("files", files),
        ("processEnv", Value::Object(env)),
        ("shows", words(&[".strada/trusted-skills.db"])),
    ];
    let before: Vec<Value> = before.iter().map(|argv| words(argv)).collect();
    more.push(("before", before.into()));
    let mut trusted = false;
    let result = observe(&setup(&full, &more), |home| {
        // The homes of the run, as `observe` names them on each system.
        let mut names = vec![("HOME".to_owned(), home.to_owned())];
        if cfg!(windows) {
            names.push(("USERPROFILE".to_owned(), home.to_owned()));
            names.push(("STRADA_HOME".to_owned(), format!("{home}/.strada")));
        }
        let env = ProcessEnv::from_entries(names);
        let project = sb_js::path::join(&[home, "work/project"]);
        let skill = sb_js::path::join(&[&project, "skills/demo"]);
        trusted = sb_rt::run(async move {
            let world = World {
                host: EnvHost::system(env.clone()),
                env,
                db: Db::spawn().unwrap(),
            };
            sb_rt::start(assess_workspace_skill_trust(
                world,
                project,
                skill,
                "demo".to_owned(),
                None,
            ))
            .await
            .unwrap()
            .trusted
        })
        .unwrap();
    });
    (ran(&result), trusted)
}

#[test]
fn trust_approves_the_launch_directorys_skill() {
    let (ran, trusted) = trust(&["trust", "demo"], "work/project", &[]);
    assert_eq!(ran.code, 0.0);
    contains(&ran.stdout, &[&approved_line()]);
    assert!(trusted);
}

#[test]
fn untrust_revokes_the_launch_directorys_approval() {
    let (ran, trusted) = trust(
        &["untrust", "demo"],
        "work/project",
        &[&["skill", "trust", "demo"]],
    );
    contains(&ran.stdout, &["approval revoked"]);
    assert!(!trusted);
}

#[test]
fn a_relative_project_is_resolved_against_the_launch_directory() {
    let (ran, trusted) = trust(&["trust", "demo", "--project", "project"], "work", &[]);
    assert_eq!(ran.code, 0.0);
    contains(&ran.stdout, &[&approved_line()]);
    assert!(trusted);
    let (ran, trusted) = trust(
        &["untrust", "demo", "--project", "project"],
        "work",
        &[&["skill", "trust", "demo", "--project", "project"]],
    );
    contains(&ran.stdout, &["approval revoked"]);
    assert!(!trusted);
}

#[test]
fn refuses_the_config_root_as_a_project() {
    let mut env = sb_js::json::Object::new();
    env.insert("STRADA_LAUNCH_CWD", Value::from("<home>"));
    let ran = command(
        &["skill", "trust", "demo", "--project", "<home>/.strada"],
        &[
            (
                "files",
                files(&[
                    (".strada/skills/demo/SKILL.md", DEMO),
                    (".strada/skills/demo/index.js", INDEX),
                ]),
            ),
            ("processEnv", Value::Object(env)),
            ("shows", words(&[".strada/trusted-skills.db"])),
        ],
    );
    assert_eq!(ran.code, 1.0);
    contains(&ran.stderr, &["managed skill directory"]);
    assert!(!ran.stdout.contains("approved for"));
}

/// `learning/storage/cross-session.test.ts`, `crossSessionCommand JSON output`.
#[test]
fn cross_session_reports_every_section() {
    let rule = |id: &str, boot: u32, hits: u32| {
        format!(
            "INSERT INTO instincts (id, name, type, status, confidence, trigger_pattern, action, context_conditions, stats, created_at, updated_at, origin_boot_count, cross_session_hit_count) VALUES ('{id}', 'Test instinct', 'error_fix', 'active', 0.8, 'cli test pattern {id}', 'a', '[]', '{{}}', {{NOW-0d}}, {{NOW-0d}}, {boot}, {hits})"
        )
    };
    let seed: Vec<Value> = [
        rule("instinct_cli_1", 1, 5),
        rule("instinct_cli_2", 2, 3),
        rule("instinct_cli_3", 1, 0),
        "INSERT INTO instinct_scopes (instinct_id, project_path, created_at) VALUES ('instinct_cli_1', '/projects/alpha', 1), ('instinct_cli_2', '/projects/beta', 1), ('instinct_cli_3', '/projects/alpha', 1), ('instinct_cli_1', '*', 1)".to_owned(),
    ]
    .into_iter()
    .map(Value::from)
    .collect();
    let ran = command(
        &["cross-session", "--json"],
        &[("seed", seed.into()), ("migrated", Value::Bool(true))],
    );
    ran.clean();
    let stats = json(&ran.stdout);
    let list = |key: &str| stats.get(key).and_then(Value::as_array).unwrap().to_vec();
    let number = |of: &Value, key: &str| of.get(key).and_then(Value::as_number).unwrap();
    let boots: Vec<(f64, f64)> = list("provenanceDistribution")
        .iter()
        .map(|r| (number(r, "bootCount"), number(r, "instinctCount")))
        .collect();
    assert_eq!(boots, [(1.0, 2.0), (2.0, 1.0)]);
    let scopes = stats.get("scopeStats").unwrap();
    assert!(number(scopes, "projectSpecific") >= 2.0);
    assert_eq!(number(scopes, "universal"), 1.0);
    let recent = list("ageHistogram")
        .into_iter()
        .find(|r| r.get("bucket") == Some(&Value::from("0-7d")))
        .unwrap();
    assert_eq!(number(&recent, "count"), 3.0);
    let hits: Vec<f64> = list("crossSessionValue")
        .iter()
        .map(|r| number(r, "hitCount"))
        .collect();
    assert_eq!(hits, [5.0, 3.0]);
    let migrations = stats.get("migrationStats").unwrap();
    assert!(number(migrations, "migrationsApplied") >= 0.0);
}
