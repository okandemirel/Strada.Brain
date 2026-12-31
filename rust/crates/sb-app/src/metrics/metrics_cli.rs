//! `metrics/metrics-cli.ts`: `strada metrics` and `strada cross-session` (registered in
//! `src/index.ts`), read-only reports over `learning.db`.

use sb_config::preset_cli::Console;
use sb_js::date::{time_clip, to_iso_string};
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, round, to_fixed};
use sb_learning::learning::storage::learning_storage::{InstinctFilter, LearningStorage};
use sb_learning::learning::storage::migrations::MigrationRunner;
use sb_learning::learning::storage::migrations::cross_session_provenance_001::migration_001_cross_session_provenance;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_records::metrics::metrics_types::{
    LifecycleData, LifecycleStatusCounts, MetricsAggregation, MetricsFilter,
};
use sb_records::metrics::parse_duration::{DURATION_FORMAT_HINT, parse_duration_window};
use sb_sqlite::Db;
use sb_values::cli::{self, Command, Flag, OptionValue, Widths, pad_end};
use sb_web::dashboard::json_views;
use sb_web::dashboard::server_system_rest::aggregate_weekly_counters;

use crate::command_io::{Io, Thrown};
use crate::storage_world::StorageWorld;

const JSON: Flag = Flag {
    long: "--json",
    description: "Output as JSON",
    value: None,
};

const fn text_option(
    long: &'static str,
    placeholder: &'static str,
    description: &'static str,
) -> Flag {
    Flag {
        long,
        description,
        value: Some(OptionValue {
            placeholder,
            default: None,
            mandatory: false,
        }),
    }
}

pub const METRICS_COMMAND: Command = Command {
    name: "metrics",
    description: "Show agent performance metrics",
    arguments: &[],
    options: &[
        JSON,
        text_option("--session", "<id>", "Filter by session/chat ID"),
        text_option("--since", "<duration>", "Time window (e.g., 1d, 7d, 1h)"),
    ],
    commands: &[],
};

pub const CROSS_SESSION_COMMAND: Command = Command {
    name: "cross-session",
    description: "Show cross-session learning statistics",
    arguments: &[],
    options: &[JSON],
    commands: &[],
};

/// The time window a report was computed over.
#[derive(Clone, Debug, PartialEq)]
pub struct MetricsWindow {
    /// Lower bound (ms since epoch) on `completed_at`; `None` for all time.
    pub since: Option<f64>,
    /// "last 7d" or "all time".
    pub label: String,
}

impl MetricsWindow {
    /// `ALL_TIME_WINDOW`.
    pub fn all_time() -> Self {
        MetricsWindow {
            since: None,
            label: "all time".to_owned(),
        }
    }

    fn to_value(&self) -> Value {
        let since = self.since.map_or(Value::Null, Value::from);
        Value::Object(
            [("since", since), ("label", self.label.as_str().into())]
                .into_iter()
                .collect(),
        )
    }
}

/// Resolves `--since` into a window; the error names the offending token.
pub fn resolve_metrics_window(since: Option<&str>) -> Result<MetricsWindow, Thrown> {
    let Some(since) = since.filter(|s| !s.is_empty()) else {
        return Ok(MetricsWindow::all_time());
    };
    let Some(window) = parse_duration_window(since) else {
        return Err(format!(
            "Unrecognized --since \"{since}\" (expected {DURATION_FORMAT_HINT})"
        ));
    };
    let label = if window.clamped_to_epoch {
        format!("last {since} (clamped to the epoch)")
    } else {
        format!("last {since}")
    };
    Ok(MetricsWindow {
        since: Some(window.since),
        label,
    })
}

fn format_window(window: &MetricsWindow) -> Result<String, Thrown> {
    let Some(since) = window.since else {
        return Ok(window.label.clone());
    };
    let at = to_iso_string(time_clip(since)).ok_or("Invalid time value")?;
    Ok(format!("{} (since {at})", window.label))
}

fn fixed(value: f64, digits: u32) -> String {
    to_fixed(value, digits).unwrap_or_default()
}

/// The readable table of an aggregation.
pub fn format_metrics_table(
    agg: &MetricsAggregation,
    window: &MetricsWindow,
) -> Result<String, Thrown> {
    let mut lines = vec![
        "Agent Performance Metrics".to_owned(),
        "========================".to_owned(),
    ];
    let mut entry = |label: &str, value: String| {
        lines.push(format!("{}{value}", pad_end(label, 24)));
    };
    entry("Window:", format_window(window)?);
    entry("Total Tasks:", number_to_string(agg.total_tasks));
    entry(
        "Completion Rate:",
        format!("{}%", fixed(agg.completion_rate * 100.0, 1)),
    );
    entry("  Success:", number_to_string(agg.success_count));
    entry("  Failure:", number_to_string(agg.failure_count));
    entry("  Partial:", number_to_string(agg.partial_count));
    entry("Avg Iterations:", fixed(agg.avg_iterations, 1));
    entry("Avg Tool Calls:", fixed(agg.avg_tool_calls, 1));
    entry(
        "Instinct Reuse:",
        format!("{}% of tasks", fixed(agg.instinct_reuse_pct, 1)),
    );
    entry(
        "Avg Instincts/Task:",
        fixed(agg.avg_instincts_per_informed_task, 1),
    );

    if let Some(lifecycle) = &agg.lifecycle {
        let counts = &lifecycle.status_counts;
        lines.push(String::new());
        lines.push("Instinct Library Health".to_owned());
        lines.push("========================".to_owned());
        let cell = |label: &str, width: usize, count: f64| {
            format!(
                "{}{}",
                pad_end(label, width),
                pad_end(&number_to_string(count), 6)
            )
        };
        lines.push(format!(
            "{}{}{}{}{}{}",
            cell("Permanent:", 14, counts.permanent),
            cell("Active:", 10, counts.active),
            cell("Cooling:", 10, counts.cooling),
            cell("Proposed:", 11, counts.proposed),
            pad_end("Deprecated:", 13),
            number_to_string(counts.deprecated)
        ));
        if let Some(latest) = lifecycle.weekly_trends.first() {
            lines.push(format!(
                "This week: {} promoted, {} deprecated, {} cooling started",
                number_to_string(latest.promoted),
                number_to_string(latest.deprecated),
                number_to_string(latest.cooling_started)
            ));
        }
    }
    Ok(lines.join("\n"))
}

/// The lifecycle counts of the instinct library; `None` when it cannot be read.
fn lifecycle_of(world: &StorageWorld<'_>, db_path: &str) -> Option<LifecycleData> {
    let db = Db::spawn().ok()?;
    let storage = LearningStorage::with_strada_home(db, db_path, world.strada_home());
    storage.initialize().ok()?;
    let read = read_lifecycle(&storage);
    // `finally`; a failure to close leaves the report as it was read.
    let _ = storage.close();
    read
}

fn read_lifecycle(storage: &LearningStorage) -> Option<LifecycleData> {
    let all = storage.get_instincts(&InstinctFilter::default()).ok()?;
    let count = |keep: &dyn Fn(&str, bool) -> bool| {
        all.iter()
            .filter(|i| keep(i.status.as_str(), i.cooling_started_at.is_some()))
            .count() as f64
    };
    let status_counts = LifecycleStatusCounts {
        permanent: count(&|status, _| status == "permanent"),
        active: count(&|status, cooling| status == "active" && !cooling),
        proposed: count(&|status, _| status == "proposed"),
        deprecated: count(&|status, _| status == "deprecated"),
        cooling: count(&|_, cooling| cooling),
    };
    let weekly_trends = aggregate_weekly_counters(&storage.get_weekly_counters(Some(4.0)).ok()?);
    Some(LifecycleData {
        status_counts,
        weekly_trends,
    })
}

fn failed(what: &str, error: impl std::fmt::Display) -> Thrown {
    format!("Failed to read {what}: {error}")
}

/// Runs `strada metrics <argv>` and returns the exit code. Must run inside `sb_rt`.
pub fn run_metrics(
    argv: &[String],
    widths: Widths,
    console: &mut Console<'_>,
    world: &StorageWorld<'_>,
) -> u8 {
    let mut io = Io::new(console);
    let invocation = match io.parsed(cli::dispatch(&["strada"], &METRICS_COMMAND, argv, widths)) {
        Ok(invocation) => invocation,
        Err(code) => return code,
    };
    let ended = metrics_command(
        invocation.flag("--json"),
        invocation.value("--session"),
        invocation.value("--since"),
        world,
        &mut io,
    );
    leave(io, ended)
}

/// `process.exit(1)` for what the command gave up on: what has no room is lost.
fn leave(mut io: Io<'_, '_>, ended: Result<(), Thrown>) -> u8 {
    match ended {
        Ok(()) => io.finish(Ok(())),
        Err(message) => {
            io.error(&message);
            1
        }
    }
}

fn metrics_command(
    json: bool,
    session: Option<&str>,
    since: Option<&str>,
    world: &StorageWorld<'_>,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let config = world
        .load_config()
        .map_err(|error| format!("Configuration error: {error}"))?;
    let db_path = StorageWorld::learning_db(&config);
    // Resolved before the storage is touched: an unreadable --since is refused.
    let window = resolve_metrics_window(since)?;

    let db = Db::spawn().map_err(|e| failed("metrics", e))?;
    let storage = MetricsStorage::new(db, db_path.clone()).with_strada_home(world.strada_home());
    storage.initialize().map_err(|e| failed("metrics", e))?;
    let filter = MetricsFilter {
        session_id: session.filter(|s| !s.is_empty()).map(str::to_owned),
        since: window.since,
        ..MetricsFilter::default()
    };
    let mut enriched = storage
        .get_aggregation(&filter)
        .map_err(|e| failed("metrics", e))?;
    enriched.lifecycle = lifecycle_of(world, &db_path);

    if json {
        let mut out: Object = json_views::aggregation(&enriched);
        if let Some(lifecycle) = &enriched.lifecycle {
            out.insert("lifecycle", json_views::lifecycle(lifecycle));
        }
        out.insert("window", window.to_value());
        io.print_json(&Value::Object(out))
            .map_err(|e| failed("metrics", e))?;
    } else {
        let table = format_metrics_table(&enriched, &window).map_err(|e| failed("metrics", e))?;
        io.log(&table);
    }
    storage.close().map_err(|e| failed("metrics", e))
}

/// Runs `strada cross-session <argv>` and returns the exit code. Must run inside `sb_rt`.
pub fn run_cross_session(
    argv: &[String],
    widths: Widths,
    console: &mut Console<'_>,
    world: &StorageWorld<'_>,
) -> u8 {
    let mut io = Io::new(console);
    let parsed = cli::dispatch(&["strada"], &CROSS_SESSION_COMMAND, argv, widths);
    let invocation = match io.parsed(parsed) {
        Ok(invocation) => invocation,
        Err(code) => return code,
    };
    let ended = cross_session_command(invocation.flag("--json"), world, &mut io);
    leave(io, ended)
}

fn cross_session_command(
    json: bool,
    world: &StorageWorld<'_>,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let config = world
        .load_config()
        .map_err(|error| format!("Configuration error: {error}"))?;
    let db_path = StorageWorld::learning_db(&config);
    let failed = |e: String| failed("cross-session stats", e);
    let storage = world.learning_storage(&config).map_err(failed)?;
    storage.initialize().map_err(|e| failed(e.to_string()))?;

    // Bring the schema up to date; the migration may already be applied.
    if let Some((db, handle)) = storage.get_database() {
        let runner = MigrationRunner::new(db, handle, db_path);
        let _ = runner.run(vec![migration_001_cross_session_provenance()]);
    }

    let stats = gather_cross_session_stats(&storage).map_err(failed)?;
    if json {
        io.print_json(&stats).map_err(failed)?;
    } else {
        let table = format_cross_session_table(&stats).map_err(failed)?;
        io.log(&table);
    }
    storage.close().map_err(|e| failed(e.to_string()))
}

fn object<const N: usize>(members: [(&str, Value); N]) -> Value {
    Value::Object(members.into_iter().collect())
}

fn member(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or(Value::Undefined)
}

fn number(value: &Value, key: &str) -> f64 {
    value.get(key).and_then(Value::as_number).unwrap_or(0.0)
}

type Rows = Vec<Value>;

fn query(db: &Db, handle: &sb_sqlite::Handle, sql: &'static str) -> Result<Rows, Thrown> {
    db.with(handle, move |c| sb_sqlite::all(c, sql, &[]))
        .map(|rows| rows.into_iter().map(Value::Object).collect())
        .map_err(|e| e.to_string())
}

/// The cross-session statistics, as `--json` prints them.
pub fn gather_cross_session_stats(storage: &LearningStorage) -> Result<Value, Thrown> {
    let Some((db, handle)) = storage.get_database() else {
        return Ok(stats(
            Vec::new(),
            (0.0, 0.0, 0.0),
            Vec::new(),
            Vec::new(),
            0.0,
        ));
    };

    let provenance = query(
        &db,
        &handle,
        "SELECT origin_boot_count, COUNT(*) as cnt FROM instincts GROUP BY origin_boot_count ORDER BY origin_boot_count",
    )?
    .iter()
    .map(|row| {
        object([
            ("bootCount", member(row, "origin_boot_count")),
            ("instinctCount", member(row, "cnt")),
        ])
    })
    .collect();

    let mut scopes = (0.0, 0.0, 0.0);
    // `instinct_scopes` may not exist yet: what was counted before the failure stays.
    let _ = count_scopes(&db, &handle, &mut scopes);

    let now = sb_rt::date_now();
    let instincts = storage
        .get_instincts(&InstinctFilter::default())
        .map_err(|e| e.to_string())?;
    let mut buckets = [
        ("0-7d", 0.0),
        ("7-30d", 0.0),
        ("30-90d", 0.0),
        ("90d+", 0.0),
    ];
    let ms_per_day = sb_contracts::learning::types::MS_PER_DAY;
    for instinct in &instincts {
        let age_days = ((now - instinct.created_at) / ms_per_day).floor();
        let at = if age_days <= 7.0 {
            0
        } else if age_days <= 30.0 {
            1
        } else if age_days <= 90.0 {
            2
        } else {
            3
        };
        if let Some(bucket) = buckets.get_mut(at) {
            bucket.1 += 1.0;
        }
    }
    let ages = buckets
        .iter()
        .map(|(bucket, count)| object([("bucket", (*bucket).into()), ("count", (*count).into())]))
        .collect();

    let values = query(
        &db,
        &handle,
        "SELECT id, name, cross_session_hit_count, confidence FROM instincts WHERE cross_session_hit_count > 0 ORDER BY cross_session_hit_count DESC LIMIT 10",
    )?
    .iter()
    .map(|row| {
        object([
            ("id", member(row, "id")),
            ("name", member(row, "name")),
            ("hitCount", member(row, "cross_session_hit_count")),
            ("confidence", member(row, "confidence")),
        ])
    })
    .collect();

    // The `migrations` table may not exist.
    let applied = query(&db, &handle, "SELECT COUNT(*) as cnt FROM migrations")
        .ok()
        .and_then(|rows| rows.first().map(|row| number(row, "cnt")))
        .unwrap_or(0.0);

    Ok(stats(provenance, scopes, ages, values, applied))
}

/// `(projectSpecific, universal, unscoped)`.
fn count_scopes(
    db: &Db,
    handle: &sb_sqlite::Handle,
    scopes: &mut (f64, f64, f64),
) -> Result<(), Thrown> {
    let rows = query(
        db,
        handle,
        "SELECT project_path, COUNT(DISTINCT instinct_id) as cnt FROM instinct_scopes GROUP BY project_path",
    )?;
    for row in &rows {
        if row
            .get("project_path")
            .and_then(Value::as_str)
            .is_some_and(|p| p.to_string_lossy() == "*")
        {
            scopes.1 = number(row, "cnt");
        } else {
            scopes.0 += number(row, "cnt");
        }
    }
    let one =
        |sql| query(db, handle, sql).map(|rows| rows.first().map_or(0.0, |r| number(r, "cnt")));
    let total = one("SELECT COUNT(*) as cnt FROM instincts")?;
    let scoped = one("SELECT COUNT(DISTINCT instinct_id) as cnt FROM instinct_scopes")?;
    scopes.2 = total - scoped;
    Ok(())
}

fn stats(
    provenance: Rows,
    (project_specific, universal, unscoped): (f64, f64, f64),
    ages: Rows,
    values: Rows,
    migrations_applied: f64,
) -> Value {
    object([
        ("provenanceDistribution", Value::Array(provenance)),
        (
            "scopeStats",
            object([
                ("projectSpecific", project_specific.into()),
                ("universal", universal.into()),
                ("unscoped", unscoped.into()),
            ]),
        ),
        ("ageHistogram", Value::Array(ages)),
        ("crossSessionValue", Value::Array(values)),
        (
            "migrationStats",
            object([("migrationsApplied", migrations_applied.into())]),
        ),
    ])
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap_or_default()
}

/// `String(row[key])`.
fn shown(row: &Value, key: &str) -> Result<String, Thrown> {
    let value = member(row, key);
    sb_js::template_string(&value, &mut sb_js::DepthGuard::new(16)).map_err(|e| e.message)
}

fn format_cross_session_table(stats: &Value) -> Result<String, Thrown> {
    let mut lines: Vec<String> = [
        "Cross-Session Learning Statistics",
        "================================",
        "",
        "Provenance Distribution (instincts per boot session)",
        "----------------------------------------------------",
    ]
    .map(str::to_owned)
    .to_vec();

    let provenance = list(stats, "provenanceDistribution");
    if provenance.is_empty() {
        lines.push("  No instincts found".to_owned());
    }
    for row in provenance {
        let boot = if member(row, "bootCount") == Value::Null {
            "Unknown".to_owned()
        } else {
            format!("Boot #{}", shown(row, "bootCount")?)
        };
        lines.push(format!(
            "  {}{} instincts",
            pad_end(&boot, 20),
            shown(row, "instinctCount")?
        ));
    }
    lines.push(String::new());

    lines.push("Scope Stats".to_owned());
    lines.push("-----------".to_owned());
    let null = Value::Null;
    let scopes = stats.get("scopeStats").unwrap_or(&null);
    for (label, key) in [
        ("Project-specific:", "projectSpecific"),
        ("Universal:", "universal"),
        ("Unscoped:", "unscoped"),
    ] {
        lines.push(format!("  {}{}", pad_end(label, 22), shown(scopes, key)?));
    }
    lines.push(String::new());

    lines.push("Age Histogram".to_owned());
    lines.push("-------------".to_owned());
    for row in list(stats, "ageHistogram") {
        lines.push(format!(
            "  {}{} instincts",
            pad_end(&shown(row, "bucket")?, 10),
            shown(row, "count")?
        ));
    }
    lines.push(String::new());

    lines.push("Cross-Session Value (top 10 most retrieved across sessions)".to_owned());
    lines.push("-----------------------------------------------------------".to_owned());
    let values = list(stats, "crossSessionValue");
    if values.is_empty() {
        lines.push("  No cross-session hits recorded".to_owned());
    }
    for row in values {
        let name = row
            .get("name")
            .and_then(Value::as_str)
            .ok_or("row.name.slice is not a function")?;
        let confidence = round(number(row, "confidence") * 100.0);
        lines.push(format!(
            "  {}{}hits  {}% confidence",
            pad_end(&name.slice(0, Some(40)).to_string_lossy(), 42),
            pad_end(&shown(row, "hitCount")?, 6),
            number_to_string(confidence)
        ));
    }
    lines.push(String::new());

    lines.push("Migrations".to_owned());
    lines.push("----------".to_owned());
    let migrations = stats.get("migrationStats").unwrap_or(&null);
    lines.push(format!(
        "  {}{}",
        pad_end("Applied:", 22),
        shown(migrations, "migrationsApplied")?
    ));
    Ok(lines.join("\n"))
}
