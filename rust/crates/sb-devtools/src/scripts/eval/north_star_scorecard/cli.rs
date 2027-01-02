//! The whole card, its text and the command line.

use sb_js::JsString;
use sb_js::json::{Object, Value, stringify_pretty};
use sb_js::number::to_fixed;
use sb_log::runtime_paths::Env;

use super::criteria::criteria;
use super::daemon_log::{Log, read_log};
use super::db_readers::{Learning, Store, read_campaign_store, read_learning};
use super::js::{
    ScoreError, column_number, column_template, exec, group, js, lossy, nullish, number, regex,
    template, units,
};
use super::platform::{Target, comparator_of, orientation_label, pipeline_label};
use super::rungs::RUNGS;
use super::sqlite_ro::{
    Source, count_of, cwd, exists, has_table, open_read_only, resolve, unreadable,
};
use super::unity_readers::{FrameworkDirs, Project, scan_project};
use super::vault_classifier::{Vault, discover_vaults, read_vault};
use super::verdict::{Item, Verdict};

pub const EXIT_MEASURED: u8 = 0;
pub const EXIT_USAGE: u8 = 2;

/// `` `${n} ${one}` `` with the plural `many`, or `one` with an s.
#[must_use]
pub fn plural(n: f64, one: &str, many: Option<&str>) -> JsString {
    if n == 1.0 {
        js![n, " ", one]
    } else {
        match many {
            Some(many) => js![n, " ", many],
            None => js![n, " ", one, "s"],
        }
    }
}

/// `pct`.
pub fn pct(part: f64, whole: f64) -> Result<JsString, ScoreError> {
    Ok(if whole > 0.0 {
        js![to_fixed((100.0 * part) / whole, 1)?, "%"]
    } else {
        js!["n/a"]
    })
}

/// `new Date(ms).toISOString()`.
fn to_iso(ms: f64) -> Result<String, ScoreError> {
    sb_js::date::to_iso_string(ms)
        .ok_or_else(|| ScoreError::thrown("RangeError", "Invalid time value"))
}

/// `isoOf`: an empty table's `min()` is NULL, and 1970 is not a date anything happened.
pub fn iso_of(ms: &Value) -> Result<JsString, ScoreError> {
    if !nullish(ms) {
        let n = column_number(ms)?;
        if n.is_finite() {
            return Ok(js![to_iso(n)?]);
        }
    }
    Ok(js!["unknown"])
}

/// The platform a caller states instead of the spec.
#[derive(Clone, Debug, Default)]
pub struct Expectations {
    pub orientation: Option<&'static str>,
    pub fps: Option<Target>,
    pub pipeline: Option<&'static str>,
}

impl Expectations {
    /// The object `parseExpectations` answers.
    #[must_use]
    pub fn json(&self) -> Value {
        let mut out = Object::new();
        if let Some(orientation) = self.orientation {
            out.insert("orientation", orientation);
        }
        if let Some(fps) = &self.fps {
            out.insert("fps", fps.json());
        }
        if let Some(pipeline) = self.pipeline {
            out.insert("pipeline", pipeline);
        }
        Value::Object(out)
    }
}

/// `parseExpectations`: a value it cannot read is a usage error.
pub fn parse_expectations(
    orientation: Option<&str>,
    fps: Option<&str>,
    pipeline: Option<&str>,
) -> Result<Expectations, ScoreError> {
    let lower = |s: &str| sb_js::to_lower_case(sb_js::trim(s));
    let mut out = Expectations::default();
    if let Some(given) = orientation {
        let known = match lower(given).as_str() {
            "portrait" => Some("portrait"),
            "landscape" => Some("landscape"),
            "any" => Some("any"),
            _ => None,
        };
        out.orientation = Some(
            known
                .filter(|v| orientation_label(v).is_some())
                .ok_or_else(|| {
                    ScoreError::Usage(format!(
                        "--expect-orientation must be portrait, landscape or any, not \"{given}\""
                    ))
                })?,
        );
    }
    if let Some(given) = fps {
        let text = units(given);
        let mut re = regex(r"^\s*(>=|≥|<=|≤|=)?\s*(\d{1,3})\s*$", "")?;
        let target = exec(&mut re, &text)?.and_then(|m| {
            let value = sb_js::number::to_number(&lossy(group(&m, &text, 2).units()));
            let sign = m.get(1).map(|_| lossy(group(&m, &text, 1).units()));
            let comparator = match sign {
                Some(sign) => comparator_of(&sign)?,
                None => "eq",
            };
            (value != 0.0).then_some(Target { comparator, value })
        });
        out.fps = Some(target.ok_or_else(|| {
            ScoreError::Usage(format!(
                "--expect-fps must be a frame rate such as 30, \">=60\" or \"<=30\", not \"{given}\""
            ))
        })?);
    }
    if let Some(given) = pipeline {
        let raw = lower(given);
        let known = match raw.as_str() {
            "builtin" | "birp" | "built-in" => Some("built-in"),
            "urp" => Some("urp"),
            "hdrp" => Some("hdrp"),
            _ => None,
        };
        out.pipeline = Some(
            known
                .filter(|v| pipeline_label(v).is_some())
                .ok_or_else(|| {
                    ScoreError::Usage(format!(
                        "--expect-pipeline must be urp, hdrp or built-in, not \"{given}\""
                    ))
                })?,
        );
    }
    Ok(out)
}

/// What `STRADA_SOURCE_CHECKOUT` says, or `None` when it says nothing.
fn explicit_source_checkout(env: &Env) -> Option<bool> {
    let raw = sb_js::to_lower_case(sb_js::trim(env.get("STRADA_SOURCE_CHECKOUT")?));
    match raw.as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultPaths {
    pub home: String,
    pub memory_dir: String,
    pub log: String,
    pub source_checkout: bool,
}

/// `defaultPaths`: where the runtime keeps its log and databases.
#[must_use]
pub fn default_paths(
    env: &Env,
    home_dir: &str,
    install_root: &str,
    platform: &str,
) -> DefaultPaths {
    let install_root = env
        .get("STRADA_INSTALL_ROOT")
        .map_or(install_root, String::as_str);
    let trimmed = |name: &str| {
        env.get(name)
            .map(|v| sb_js::trim(v))
            .filter(|v| !v.is_empty())
    };
    let source_checkout = explicit_source_checkout(env)
        .unwrap_or_else(|| exists(&sb_js::path::join(&[install_root, ".git"])));
    let home = if source_checkout {
        install_root.to_owned()
    } else if let Some(strada_home) = trimmed("STRADA_HOME") {
        let base = trimmed("STRADA_LAUNCH_CWD").map_or_else(cwd, str::to_owned);
        sb_js::path::resolve(&[&base, strada_home], cwd)
    } else if platform == "win32" {
        let local = env
            .get("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map_or_else(
                || sb_js::path::join(&[home_dir, "AppData", "Local"]),
                String::clone,
            );
        sb_js::path::join(&[&local, "Strada"])
    } else {
        sb_js::path::join(&[home_dir, ".strada"])
    };
    let under = |value: &str| sb_js::path::resolve(&[&home, value], cwd);
    DefaultPaths {
        memory_dir: under(trimmed("MEMORY_DB_PATH").unwrap_or(".strada-memory")),
        log: under(trimmed("LOG_FILE").unwrap_or("strada-brain.log")),
        source_checkout,
        home,
    }
}

/// What the rungs and criteria read.
pub struct Context {
    pub campaigns_src: Source,
    pub tasks_src: Source,
    pub learning_src: Source,
    pub store: Option<Store>,
    pub learning: Option<Learning>,
    pub log: Log,
    pub log_path: String,
    pub brain_root: String,
    pub project_path: Option<String>,
    pub project: Option<Project>,
    pub upstream: Option<String>,
    pub vaults: Vec<Vault>,
    pub campaign_filter: Option<String>,
    pub expect: Expectations,
}

/// The CLI's flags.
#[derive(Clone, Debug, Default)]
pub struct Args {
    pub project: Option<String>,
    pub home: Option<String>,
    pub memory_dir: Option<String>,
    pub campaigns_db: Option<String>,
    pub tasks_db: Option<String>,
    pub learning_db: Option<String>,
    pub vaults: Vec<String>,
    pub upstream: Option<String>,
    pub log: Option<String>,
    pub brain_root: Option<String>,
    pub campaign: Option<String>,
    pub expect_orientation: Option<String>,
    pub expect_fps: Option<String>,
    pub expect_pipeline: Option<String>,
    pub json: bool,
    pub help: bool,
}

/// What `scoreNorthStar` takes from its caller beside the flags.
pub struct World<'a> {
    pub env: &'a Env,
    pub home_dir: &'a str,
    /// The checkout the script belongs to.
    pub repo_root: &'a str,
    /// `opts.now`; the clock when `None`.
    pub now: Option<f64>,
}

fn platform_name() -> &'static str {
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

fn tally(items: &[Item]) -> Value {
    let of = |verdict| Value::Number(items.iter().filter(|i| i.verdict == verdict).count() as f64);
    let mut out = Object::new();
    out.insert("pass", of(Verdict::Pass));
    out.insert("fail", of(Verdict::Fail));
    out.insert("notMeasured", of(Verdict::NotMeasured));
    Value::Object(out)
}

fn object(entries: Vec<(&str, Value)>) -> Value {
    let mut out = Object::new();
    for (key, value) in entries {
        out.insert(key, value);
    }
    Value::Object(out)
}

fn path_value(path: Option<&str>) -> Value {
    path.map_or(Value::Null, Value::from)
}

fn describe(src: &Source, extra: Vec<(&str, Value)>) -> Value {
    let path = path_value(src.path.as_deref());
    if src.db.is_some() {
        let mut entries = vec![("path", path), ("read", Value::Bool(true))];
        entries.extend(extra);
        object(entries)
    } else {
        object(vec![
            ("path", path),
            ("read", Value::Bool(false)),
            ("cause", path_value(src.cause.as_deref())),
        ])
    }
}

/// `taskFacts`: facts that are not rungs.
fn task_facts(tasks: &Source) -> Result<Value, ScoreError> {
    let cause = |text: &str| object(vec![("cause", Value::from(text))]);
    let Some(db) = &tasks.db else {
        return Ok(object(vec![("cause", path_value(tasks.cause.as_deref()))]));
    };
    if !has_table(db, "tasks")? {
        return Ok(cause(&format!("{} has no tasks table", tasks.shown_path())));
    }
    let filter = "COALESCE(origin, 'user') = 'user'";
    let read = (|| -> Result<Value, ScoreError> {
        let mut by_status = Object::new();
        let sql = format!("SELECT status, count(*) AS n FROM tasks WHERE {filter} GROUP BY status");
        let column = |r: &Object, name: &str| r.get(name).cloned().unwrap_or(Value::Undefined);
        for r in sb_sqlite::all(db, &sql, &[])? {
            let status = column_template(&column(&r, "status"))?;
            let n = column_number(&column(&r, "n"))?;
            // Assigning a number to `__proto__` does nothing.
            if status.to_utf8().as_deref() != Some("__proto__") {
                by_status.insert(status, n);
            }
        }
        let sql =
            "SELECT min(created_at) AS first, max(created_at) AS last, count(*) AS n FROM tasks";
        let span = sb_sqlite::get(db, sql, &[])?.unwrap_or_default();
        let sql = format!(
            "SELECT max(COALESCE(completed_at, updated_at)) AS at FROM tasks WHERE {filter} AND status = 'completed'"
        );
        let last = sb_sqlite::get(db, &sql, &[])?.unwrap_or_default();
        let user = by_status
            .iter()
            .fold(0.0, |a, (_, n)| a + n.as_number().unwrap_or(0.0));
        let total = count_of(db, "SELECT count(*) FROM tasks", &[])?;
        Ok(object(vec![
            ("tasks", Value::Number(total)),
            ("userTasks", Value::Number(user)),
            ("byStatus", Value::Object(by_status)),
            ("first", column(&span, "first")),
            ("last", column(&span, "last")),
            (
                "lastCompletedUserTask",
                match column(&last, "at") {
                    Value::Undefined => Value::Null,
                    at => at,
                },
            ),
        ]))
    })();
    Ok(read.unwrap_or_else(|error| cause(&unreadable(tasks, &error))))
}

fn given(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

/// `scoreNorthStar`: measure everything. An absent source turns the rungs that need it into
/// "not measured".
pub fn score_north_star(opts: &Args, world: &World<'_>) -> Result<Value, ScoreError> {
    let expect = parse_expectations(
        opts.expect_orientation.as_deref(),
        opts.expect_fps.as_deref(),
        opts.expect_pipeline.as_deref(),
    )?;
    let defaults = default_paths(world.env, world.home_dir, world.repo_root, platform_name());
    let home = given(&opts.home).map_or_else(|| defaults.home.clone(), resolve);
    let memory_dir = match given(&opts.memory_dir) {
        Some(dir) => resolve(dir),
        None if given(&opts.home).is_some() => sb_js::path::join(&[&home, ".strada-memory"]),
        None => defaults.memory_dir.clone(),
    };
    let database = |label: &'static str, given: &Option<String>| {
        let path = given
            .clone()
            .unwrap_or_else(|| sb_js::path::join(&[&memory_dir, label]));
        open_read_only(label, &path)
    };
    let mut campaigns_src = database("campaigns.db", &opts.campaigns_db);
    let tasks_src = database("tasks.db", &opts.tasks_db);
    let learning_src = database("learning.db", &opts.learning_db);
    let log_path = match &opts.log {
        Some(log) => resolve(log),
        None if given(&opts.home).is_some() => {
            resolve(&sb_js::path::join(&[&home, "strada-brain.log"]))
        }
        None => resolve(&defaults.log),
    };

    let mut store = None;
    if let Some(db) = &campaigns_src.db {
        let read = read_campaign_store(&campaigns_src, db, opts.campaign.as_deref())
            .unwrap_or_else(|error| Err(unreadable(&campaigns_src, &error)));
        match read {
            Err(cause) => {
                campaigns_src.cause = Some(cause);
                campaigns_src.db = None;
            }
            Ok(found) => {
                if let Some(id) = given(&opts.campaign)
                    && found.campaigns().is_empty()
                {
                    return Err(ScoreError::Usage(format!(
                        "campaign {id} is not in {}",
                        campaigns_src.shown_path()
                    )));
                }
                store = Some(found);
            }
        }
    }
    let project = given(&opts.project).map(scan_project).transpose()?;
    let scanned = project
        .as_ref()
        .and_then(|p| p.scanned.as_ref().ok().map(|s| (p, s)));
    let no_dirs = FrameworkDirs::default();
    let upstream = given(&opts.upstream).map(resolve);
    let explicit: Vec<String> = opts.vaults.iter().map(|p| resolve(p)).collect();
    let vault_paths = discover_vaults(
        scanned.as_ref().map(|(p, _)| p.project.as_str()),
        &explicit,
        scanned.as_ref().map_or(&no_dirs, |(_, s)| &s.packages.dirs),
    );
    let learning = learning_src
        .db
        .as_ref()
        .map(|db| read_learning(&learning_src, db))
        .transpose()?;
    let log = read_log(&log_path)?;
    let ctx = Context {
        log,
        log_path,
        brain_root: resolve(opts.brain_root.as_deref().unwrap_or(world.repo_root)),
        project_path: given(&opts.project).map(resolve),
        vaults: vault_paths
            .iter()
            .map(|p| read_vault(p, upstream.as_deref()))
            .collect(),
        upstream,
        project,
        campaigns_src,
        tasks_src,
        learning_src,
        store,
        learning,
        campaign_filter: opts.campaign.clone(),
        expect,
    };
    let rungs = RUNGS
        .iter()
        .map(|rung| rung(&ctx))
        .collect::<Result<Vec<_>, _>>()?;
    let crit = criteria(&ctx)?;
    let generated_at = to_iso(world.now.unwrap_or_else(crate::scripts::support::date_now))?;

    let campaigns = ctx.store.as_ref().map_or(0, |s| s.all.len());
    let log_source = match &ctx.log.cause {
        Some(cause) => object(vec![
            ("path", Value::from(ctx.log_path.as_str())),
            ("read", Value::Bool(false)),
            ("cause", Value::from(cause.as_str())),
        ]),
        None => {
            let loads = ctx.log.boots.iter().filter(|b| !b.loads.is_empty()).count();
            object(vec![
                ("path", Value::from(ctx.log_path.as_str())),
                ("read", Value::Bool(true)),
                ("files", Value::Number(ctx.log.files.len() as f64)),
                ("boots", Value::Number(ctx.log.boots.len() as f64)),
                ("mcpLoads", Value::Number(loads as f64)),
            ])
        }
    };
    let unread = |path: Value, cause: &str| {
        object(vec![
            ("path", path),
            ("read", Value::Bool(false)),
            ("cause", Value::from(cause)),
        ])
    };
    let project_source = match (&ctx.project_path, &ctx.project) {
        (Some(path), Some(project)) => match &project.scanned {
            Err(cause) => unread(Value::from(path.as_str()), cause),
            Ok(scanned) => object(vec![
                ("path", Value::from(path.as_str())),
                ("read", Value::Bool(true)),
                ("gameFiles", Value::Number(scanned.code.game_files as f64)),
            ]),
        },
        _ => unread(Value::Null, "no --project was given"),
    };
    let vaults: Vec<Value> = ctx
        .vaults
        .iter()
        .map(|v| match &v.read {
            Err(cause) => unread(Value::from(v.path.as_str()), cause),
            Ok(index) => object(vec![
                ("path", Value::from(v.path.as_str())),
                ("read", Value::Bool(true)),
                ("files", Value::Number(index.files as f64)),
                ("counts", Value::Object(index.counts.clone())),
                ("mode", index.mode.clone()),
            ]),
        })
        .collect();

    let card = object(vec![
        ("scorecard", Value::from("north-star")),
        ("version", Value::Number(1.0)),
        ("generatedAt", Value::from(generated_at.as_str())),
        (
            "scope",
            object(vec![
                ("campaign", path_value(ctx.campaign_filter.as_deref())),
                ("proofCampaign", crit.campaign.clone()),
                (
                    "proofCampaignChosenBy",
                    Value::from(crit.chosen_by.as_str()),
                ),
            ]),
        ),
        (
            "sources",
            object(vec![
                (
                    "campaignsDb",
                    describe(
                        &ctx.campaigns_src,
                        vec![("campaigns", Value::Number(campaigns as f64))],
                    ),
                ),
                ("tasksDb", describe(&ctx.tasks_src, Vec::new())),
                ("learningDb", describe(&ctx.learning_src, Vec::new())),
                ("log", log_source),
                ("project", project_source),
                ("vaults", Value::Array(vaults)),
                ("upstream", path_value(ctx.upstream.as_deref())),
                ("brainRoot", Value::from(ctx.brain_root.as_str())),
            ]),
        ),
        (
            "rungs",
            Value::Array(rungs.iter().map(Item::value).collect()),
        ),
        (
            "criteria",
            Value::Array(crit.list.iter().map(Item::value).collect()),
        ),
        (
            "facts",
            object(vec![("tasks", task_facts(&ctx.tasks_src)?)]),
        ),
        (
            "score",
            object(vec![
                ("rungs", tally(&rungs)),
                ("criteria", tally(&crit.list)),
            ]),
        ),
    ]);
    Ok(card)
}

// ─── text output ─────────────────────────────────────────────────────────────

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    super::js::prop(value, key)
}

fn text(value: &Value, key: &str) -> Result<JsString, ScoreError> {
    template(field(value, key))
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    field(value, key).as_array().unwrap_or_default()
}

fn format_item(label: JsString, item: &Value) -> Result<JsString, ScoreError> {
    let verdict = if super::js::is_str(field(item, "verdict"), Verdict::NotMeasured.as_str()) {
        js!["not measured: ", text(item, "cause")?]
    } else {
        text(item, "verdict")?
    };
    let mut lines = vec![js![label, " ", text(item, "title")?, ": ", verdict]];
    for c in list(item, "checks") {
        let mark = match field(c, "ok") {
            Value::Bool(true) => "+",
            Value::Bool(false) => "x",
            _ => "?",
        };
        lines.push(js!["      ", mark, " ", text(c, "text")?]);
    }
    for n in list(item, "notes") {
        lines.push(js!["      · ", template(n)?]);
    }
    Ok(super::js::join(&lines, "\n"))
}

fn source_line(name: &str, s: &Value) -> Result<JsString, ScoreError> {
    let name = format!("{name:<13}");
    if !sb_js::json::truthy(field(s, "read")) {
        return Ok(js!["  ", name, " ", text(s, "cause")?]);
    }
    let mut extra = Vec::new();
    if let Value::Object(entries) = s {
        for (key, value) in entries.iter() {
            let key_text = key.to_string_lossy();
            if !["path", "read", "counts", "mode"].contains(&key_text.as_str()) {
                extra.push(js![key, " ", template(value)?]);
            }
        }
    }
    let extra = super::js::join(&extra, ", ");
    let extra = if extra.is_empty() {
        js![""]
    } else {
        js![" (", extra, ")"]
    };
    Ok(js!["  ", name, " ", text(s, "path")?, extra])
}

/// `formatReport`: the card as text.
pub fn format_report(card: &Value) -> Result<JsString, ScoreError> {
    let mut out = Vec::new();
    let sources = field(card, "sources");
    let scope = field(card, "scope");
    out.push(js!["North-star scorecard, ", text(card, "generatedAt")?]);
    out.push(js!["Sources (read-only):"]);
    for (name, key) in [
        ("campaigns.db", "campaignsDb"),
        ("tasks.db", "tasksDb"),
        ("learning.db", "learningDb"),
        ("daemon log", "log"),
        ("project", "project"),
    ] {
        out.push(source_line(name, field(sources, key))?);
    }
    let vaults = list(sources, "vaults");
    if vaults.is_empty() {
        out.push(js!["  ", format!("{:<13}", "vault"), " none found"]);
    }
    for v in vaults {
        out.push(source_line("vault", v)?);
    }
    let campaign = field(scope, "campaign");
    let scoped = if sb_js::json::truthy(campaign) {
        js!["campaign ", template(campaign)?]
    } else {
        js!["all campaigns"]
    };
    out.push(js!["Scope: ", scoped]);
    out.push(js![""]);
    out.push(js!["Rungs"]);
    let rungs = list(card, "rungs");
    for r in rungs {
        let id = format!("  {:>2}.", text(r, "id")?.to_string_lossy());
        out.push(format_item(js![id], r)?);
    }
    let score = field(card, "score");
    let s = field(score, "rungs");
    out.push(js![
        "Score: ",
        text(s, "pass")?,
        " of ",
        rungs.len(),
        " rungs pass, ",
        text(s, "fail")?,
        " fail, ",
        text(s, "notMeasured")?,
        " not measured"
    ]);
    out.push(js![""]);
    let proof = field(scope, "proofCampaign");
    let chosen = text(scope, "proofCampaignChosenBy")?;
    let chosen = if sb_js::json::truthy(proof) {
        js!["campaign ", column_template(proof)?, ", ", chosen]
    } else {
        chosen
    };
    out.push(js!["Proof-run criteria (", chosen, ")"]);
    let criteria = list(card, "criteria");
    for c in criteria {
        out.push(format_item(js!["   ", text(c, "id")?, "."], c)?);
    }
    let t = field(score, "criteria");
    out.push(js![
        "Criteria: ",
        text(t, "pass")?,
        " of ",
        criteria.len(),
        " pass, ",
        text(t, "fail")?,
        " fail, ",
        text(t, "notMeasured")?,
        " not measured"
    ]);
    out.push(js![""]);
    out.push(js!["Facts"]);
    let tf = field(field(card, "facts"), "tasks");
    let cause = field(tf, "cause");
    if sb_js::json::truthy(cause) {
        out.push(js!["  tasks: ", template(cause)?]);
    } else {
        let by_status = field(tf, "byStatus");
        let st = |k: &str| match field(by_status, k) {
            v if nullish(v) => Ok::<_, ScoreError>((js!["0"], 0.0)),
            v => Ok((template(v)?, number(v)?)),
        };
        let user = number(field(tf, "userTasks"))?;
        let (completed, blocked) = (st("completed")?, st("blocked")?);
        out.push(js![
            "  tasks.db ",
            iso_of(field(tf, "first"))?,
            " → ",
            iso_of(field(tf, "last"))?,
            ": ",
            text(tf, "userTasks")?,
            " user tasks, ",
            completed.0,
            " completed (",
            pct(completed.1, user)?,
            "), ",
            blocked.0,
            " blocked (",
            pct(blocked.1, user)?,
            "), ",
            st("cancelled")?.0,
            " cancelled, ",
            st("failed")?.0,
            " failed; last completed user task ",
            iso_of(field(tf, "lastCompletedUserTask"))?
        ]);
    }
    Ok(super::js::join(&out, "\n"))
}

// ─── CLI ─────────────────────────────────────────────────────────────────────

pub const HELP: &str = "north-star-scorecard.mjs — the ten north-star rungs and the proof-run criteria (roadmap WP-0.2)

  --project <dir>         Unity project to scan (rungs 6-7, criteria E-G, I)
  --home <dir>            where the runtime keeps its log and databases (default: as resolveRuntimePaths
                          decides it: this checkout when it is a source checkout, else $STRADA_HOME or ~/.strada)
  --memory-dir <dir>      directory holding the databases (default $MEMORY_DB_PATH or <home>/.strada-memory)
                          values set only in the home's .env are not read: pass them here or with --log
  --campaigns-db <path>   campaigns.db, overriding --memory-dir (likewise --tasks-db, --learning-db)
  --vault <index.db>      a vault index to read (repeatable; <project>/.strada/vault/index.db and
                          framework vaults under <project>/Packages are found by themselves)
  --upstream <dir>        directory holding the Strada.Core / Strada.Modules / Strada.MCP checkouts,
                          to tell vendored framework files from notes runs wrote into them
  --log <path>            daemon log for rung 1, read with its rotated archives (default <home>/strada-brain.log)
  --brain-root <dir>      Brain checkout whose HEAD rung 1 compares the boot with (default: this repository)
  --campaign <id>         measure one campaign only (the proof run)
  --expect-orientation <portrait|landscape|any>
  --expect-fps <n|\">=n\"|\"<=n\">
  --expect-pipeline <urp|hdrp|built-in>
                          the platform criterion G holds the project to, in place of what the proof
                          campaign's GDD states (by default each is read from it; one it does not
                          state is not measured)
  --json                  machine-readable output

Every database is opened read-only. exit 0 printed · 2 bad invocation or unknown --campaign";

/// `parseArgs`; the error is the message of a bad invocation.
pub fn parse_args(argv: &[String]) -> Result<Args, String> {
    let mut args = Args::default();
    let mut rest = argv.iter();
    while let Some(a) = rest.next() {
        let slot = match a.as_str() {
            "--project" => Some(&mut args.project),
            "--home" => Some(&mut args.home),
            "--memory-dir" => Some(&mut args.memory_dir),
            "--campaigns-db" => Some(&mut args.campaigns_db),
            "--tasks-db" => Some(&mut args.tasks_db),
            "--learning-db" => Some(&mut args.learning_db),
            "--upstream" => Some(&mut args.upstream),
            "--log" => Some(&mut args.log),
            "--brain-root" => Some(&mut args.brain_root),
            "--campaign" => Some(&mut args.campaign),
            "--expect-orientation" => Some(&mut args.expect_orientation),
            "--expect-fps" => Some(&mut args.expect_fps),
            "--expect-pipeline" => Some(&mut args.expect_pipeline),
            _ => None,
        };
        // A name every object answers to passes for a flag that takes a value.
        let valued = slot.is_some() || a == "--vault" || INHERITED.contains(&a.as_str());
        if valued {
            let value = rest.next().filter(|v| !v.starts_with("--"));
            let Some(value) = value else {
                return Err(format!("{a} needs a value"));
            };
            match slot {
                Some(slot) => *slot = Some(value.clone()),
                None if a == "--vault" => args.vaults.push(value.clone()),
                None => {}
            }
        } else if a == "--json" {
            args.json = true;
        } else if a == "-h" || a == "--help" {
            args.help = true;
        } else {
            return Err(format!("unknown argument: {a}"));
        }
    }
    Ok(args)
}

/// The names `valued[a] !== undefined` also holds for, from the object's prototype.
const INHERITED: [&str; 12] = [
    "constructor",
    "__proto__",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "toLocaleString",
];

/// The command. `out` and `err` take one `console` call or `write` without its last newline.
pub fn main(
    argv: &[String],
    env: &Env,
    repo_root: &str,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> u8 {
    let args = match parse_args(argv) {
        Ok(args) => args,
        Err(error) => {
            err(&error);
            err(HELP);
            return EXIT_USAGE;
        }
    };
    if args.help {
        out(HELP);
        return EXIT_MEASURED;
    }
    let home_dir = sb_log::runtime_paths::home_dir();
    let world = World {
        env,
        home_dir: &home_dir,
        repo_root,
        now: None,
    };
    let card = match score_north_star(&args, &world) {
        Ok(card) => card,
        Err(ScoreError::Usage(message)) => {
            err(&message);
            return EXIT_USAGE;
        }
        Err(error) => {
            err(&format!("scorecard failed: {error}"));
            return EXIT_USAGE;
        }
    };
    let report = if args.json {
        stringify_pretty(&card, "  ").map_err(ScoreError::from)
    } else {
        format_report(&card).map(|r| r.to_string_lossy())
    };
    match report {
        Ok(report) => {
            out(&report);
            EXIT_MEASURED
        }
        // Thrown outside the `try`: Node dies of it.
        Err(error) => {
            err(&error.to_string());
            1
        }
    }
}
