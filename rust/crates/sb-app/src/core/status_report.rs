//! `core/status-report.ts`: what `strada status` reads and says about a running install.

use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::{CampaignStorage, CampaignStorageOptions};
use sb_acceptance::campaign::model::Campaign;
use sb_js::json::{self, Object, Value};
use sb_js::number::{number_to_string, to_number};
use sb_js::{DepthGuard, JsError, JsString, is_js_space, path, template_units};
use sb_net::net::{Client, Fetch, RequestInit};
use sb_providers::agents::context_ceilings::{CONTEXT_CEILINGS_FILE, read_context_ceilings};
use sb_rt::{AbortController, AbortReason, date_now, set_timeout, start};
use sb_sqlite::Db;

use super::auto_updater::UpdateError;
use super::update_history::{
    describe_ago, describe_span, describe_update_event, describe_update_hold, describe_when,
    read_update_history, read_update_hold,
};

pub const PROVIDER_HEALTH_FILE: &str = "provider-health.json";
pub const CAMPAIGNS_DB_FILE: &str = "campaigns.db";

/// Nesting at which Node gives up on an array it joins into a text.
const JOIN_DEPTH: usize = 4_400;

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderBench {
    /// Whatever JSON it is; it becomes a text as the line is written.
    pub name: Value,
    pub status: JsString,
    pub consecutive_failures: f64,
    pub cooldown_until: f64,
    pub last_error: JsString,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CampaignSnapshot {
    pub id: String,
    pub state: String,
    pub project_root: String,
    pub milestone_index: f64,
    pub milestone_count: usize,
    /// Whatever JSON the ladder holds; the two become texts as the line is written.
    pub milestone_title: Option<Value>,
    pub milestone_status: Option<Value>,
    pub updated_at: f64,
    /// The column: a text, or a blob.
    pub last_error: Option<Value>,
    pub auto_revive_at: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HealthProbe {
    pub reachable: bool,
    /// `body.status`, whatever JSON it is; `None` where it is absent or `null`.
    pub status: Option<Value>,
    pub uptime_seconds: Option<f64>,
    pub detail: Option<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderBenches {
    pub readable: bool,
    pub path: String,
    pub benched: Vec<ProviderBench>,
    pub total: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CampaignLists {
    pub active: Vec<CampaignSnapshot>,
    pub awaiting_revive: Vec<CampaignSnapshot>,
    pub last_terminal: Option<CampaignSnapshot>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CampaignsRead {
    pub readable: bool,
    pub path: String,
    pub lists: CampaignLists,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UpdateRead {
    pub path: String,
    pub last: Option<Value>,
    pub hold: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StatusReport {
    pub now: f64,
    pub health: HealthProbe,
    pub providers: ProviderBenches,
    /// Context ceilings learned from hard timeouts: provider to
    /// `{ceiling, observedTokens, learnedAt}`.
    pub ceilings: json::Object,
    pub campaigns: CampaignsRead,
    pub update: UpdateRead,
}

pub type LoadCampaigns = Rc<dyn Fn(&str) -> Result<CampaignLists, String>>;

#[derive(Clone, Default)]
pub struct GatherOptions {
    pub memory_db_path: String,
    pub install_root: String,
    /// Where the updater keeps its history and hold; `install_root` when absent.
    pub update_records_root: Option<String>,
    pub health_url: Option<String>,
    pub now: Option<f64>,
    /// `fetchImpl`; Node's `fetch` when absent.
    pub fetch: Option<Rc<dyn Fetch>>,
    /// Defaults to opening the campaigns database.
    pub load_campaigns: Option<LoadCampaigns>,
}

pub async fn gather_status_report(opts: &GatherOptions) -> StatusReport {
    let now = opts.now.unwrap_or_else(date_now);
    let provider_path = path::join(&[&opts.memory_db_path, PROVIDER_HEALTH_FILE]);
    let campaigns_path = path::join(&[&opts.memory_db_path, CAMPAIGNS_DB_FILE]);
    let fetch = opts
        .fetch
        .clone()
        .unwrap_or_else(|| Rc::new(Client::global()));
    let url = opts.health_url.clone();
    let health = start(async move { probe_health(url.as_deref(), fetch.as_ref()).await }).await;
    let records_root = opts
        .update_records_root
        .as_deref()
        .unwrap_or(&opts.install_root);
    StatusReport {
        now,
        health,
        providers: read_provider_benches(&provider_path, now),
        ceilings: read_context_ceilings(&path::join(&[
            &opts.memory_db_path,
            CONTEXT_CEILINGS_FILE,
        ])),
        campaigns: read_campaigns(&campaigns_path, opts.load_campaigns.as_ref()),
        update: UpdateRead {
            path: opts.install_root.clone(),
            last: read_update_history(records_root).pop(),
            hold: read_update_hold(records_root),
        },
    }
}

async fn probe_health(url: Option<&str>, fetch: &dyn Fetch) -> HealthProbe {
    let unreachable = |detail: JsString| HealthProbe {
        detail: Some(detail),
        ..HealthProbe::default()
    };
    let Some(url) = url.filter(|u| !u.is_empty()) else {
        return unreachable("no web port configured".into());
    };
    let controller = AbortController::new();
    let aborter = controller.clone();
    let timer = set_timeout(2000.0, move || aborter.abort(AbortReason::Aborted));
    let init = RequestInit {
        signal: Some(controller.signal().clone()),
        ..RequestInit::default()
    };
    let probe = async {
        let res = fetch.fetch(url, init).await.map_err(|e| e.message_js())?;
        if !res.ok() {
            return Ok(unreachable(
                format!("HTTP {}", number_to_string(res.status))
                    .as_str()
                    .into(),
            ));
        }
        // The deadline covers the body too.
        let text = res.text().await.map_err(|e| e.message_js())?;
        let body = json::parse(&text).map_err(|e| JsString::from(e.message.as_str()))?;
        if matches!(body, Value::Null) {
            return Err(JsString::from(
                "Cannot read properties of null (reading 'status')",
            ));
        }
        let member = |name: &str| body.as_object().and_then(|o| o.get(name));
        Ok(HealthProbe {
            reachable: true,
            status: member("status")
                .filter(|v| !matches!(v, Value::Null | Value::Undefined))
                .cloned(),
            uptime_seconds: member("uptime").and_then(Value::as_number),
            detail: None,
        })
    };
    let out = probe
        .await
        .unwrap_or_else(|message| unreachable(message.slice(0, Some(120))));
    timer.clear();
    out
}

/// `typeof value === "string" ? value : fallback`.
fn string_or(value: Option<&Value>, fallback: &str) -> JsString {
    value
        .and_then(Value::as_str)
        .cloned()
        .unwrap_or_else(|| fallback.into())
}

/// `${value}`.
fn text_of(value: &Value) -> Result<JsString, JsError> {
    template_units(value, &mut DepthGuard::new(JOIN_DEPTH))
}

/// The benches in effect at `now`, and how many providers the file tracks. Any shape the loop of
/// the original throws on reads as not readable.
fn benches_of(text: &str, now: f64) -> Option<(Vec<ProviderBench>, usize)> {
    let raw = json::parse(text).ok()?;
    // The `entries` of an array is its method, which the loop cannot walk.
    if matches!(raw, Value::Null | Value::Array(_)) {
        return None;
    }
    let entries = raw.as_object().and_then(|o| o.get("entries"));
    let entries: &[Value] = match entries {
        None | Some(Value::Null) => &[],
        Some(Value::Array(items)) => items,
        // An empty text is iterable and yields nothing; every other one yields texts of one
        // character, whose second member is `undefined`.
        Some(Value::String(s)) if s.is_empty() => &[],
        Some(_) => return None,
    };
    let mut benched = Vec::new();
    for entry in entries {
        let (name, record) = match entry {
            Value::Array(pair) => (pair.first().cloned(), pair.get(1).cloned()),
            Value::String(s) => {
                let mut points = char::decode_utf16(s.units().iter().copied()).map(|c| match c {
                    Ok(c) => Value::from(c.to_string().as_str()),
                    Err(lone) => Value::from(JsString::from_units(vec![lone.unpaired_surrogate()])),
                });
                (points.next(), points.next())
            }
            _ => return None,
        };
        let record = record?;
        if matches!(record, Value::Null | Value::Undefined) {
            return None;
        }
        let member = |key: &str| record.as_object().and_then(|o| o.get(key));
        let cooldown_until = member("cooldownUntil")
            .and_then(Value::as_number)
            .unwrap_or(0.0);
        let status = string_or(member("status"), "unknown");
        if cooldown_until > now {
            benched.push(ProviderBench {
                name: name.unwrap_or(Value::Undefined),
                status,
                consecutive_failures: member("consecutiveFailures")
                    .and_then(Value::as_number)
                    .unwrap_or(0.0),
                cooldown_until,
                last_error: string_or(member("lastError"), ""),
            });
        }
    }
    // A difference that is no number leaves the two as they stand.
    sb_js::sort_by(&mut benched, |a, b| b.cooldown_until - a.cooldown_until);
    Some((benched, entries.len()))
}

pub fn read_provider_benches(path: &str, now: f64) -> ProviderBenches {
    let read = std::path::Path::new(path)
        .exists()
        .then(|| std::fs::read(path).ok())
        .flatten()
        .and_then(|bytes| benches_of(&String::from_utf8_lossy(&bytes), now));
    match read {
        Some((benched, total)) => ProviderBenches {
            readable: true,
            path: path.to_owned(),
            benched,
            total,
        },
        None => ProviderBenches {
            path: path.to_owned(),
            ..ProviderBenches::default()
        },
    }
}

fn read_campaigns(path: &str, load: Option<&LoadCampaigns>) -> CampaignsRead {
    let lists = std::path::Path::new(path).exists().then(|| match load {
        Some(load) => load(path).ok(),
        None => load_campaigns_from_db(path).ok(),
    });
    let readable = matches!(lists, Some(Some(_)));
    CampaignsRead {
        readable,
        path: path.to_owned(),
        lists: lists.flatten().unwrap_or_default(),
    }
}

fn load_campaigns_from_db(db_path: &str) -> Result<CampaignLists, String> {
    // Read-only: status must not migrate or lock a live daemon's database.
    let db = Db::spawn().map_err(|e| e.to_string())?;
    let storage = CampaignStorage::new(db, db_path, CampaignStorageOptions { read_only: true })
        .map_err(|e| e.to_string())?;
    let lists = (|| {
        let snapshots = |rows: Vec<Object>| {
            rows.iter()
                .map(stored_snapshot)
                .collect::<Result<Vec<_>, _>>()
        };
        let active = storage.active_rows().map_err(|e| e.to_string())?;
        let failed = storage.failed_rows().map_err(|e| e.to_string())?;
        let terminal = storage
            .recent_terminal_rows(Some(1.0), false)
            .map_err(|e| e.to_string())?;
        let mut awaiting_revive = snapshots(failed)?;
        awaiting_revive.retain(|c| c.auto_revive_at.is_some());
        Ok(CampaignLists {
            active: snapshots(active)?,
            awaiting_revive,
            last_terminal: snapshots(terminal)?.into_iter().next(),
        })
    })();
    storage.close().map_err(|e| e.to_string())?;
    lists
}

/// A row as the original's status reads it. Three of its column readers trim the value and
/// throw on a blob, which leaves the whole database "not readable".
fn stored_snapshot(row: &Object) -> Result<CampaignSnapshot, String> {
    const TRIMMED: [&str; 3] = [
        "pending_coverage_gaps",
        "verified_sessions",
        "requirements_json",
    ];
    if TRIMMED
        .iter()
        .any(|column| matches!(row.get(*column), Some(Value::Object(_))))
    {
        return Err("raw.trim is not a function".to_owned());
    }
    let campaign = CampaignStorage::campaign_of(row);
    Ok(as_stored(snapshot_of(&campaign), row))
}

/// The original reads the ladder, its index and the two texts of a row as they are stored,
/// where the port's campaign holds them as their own types.
fn as_stored(mut snapshot: CampaignSnapshot, row: &Object) -> CampaignSnapshot {
    // `JSON.parse(column)`, of a blob too.
    let ladder = row
        .get("milestones_json")
        .and_then(|raw| json::parse_js(&column_text(raw)).ok());
    let ladder = ladder
        .as_ref()
        .and_then(Value::as_array)
        .unwrap_or_default();
    // `milestones[current]`: a number that counts, or a key that spells one.
    let (index, at) = match row.get("current_milestone") {
        Some(Value::Number(n)) => (*n, (*n >= 0.0 && n.fract() == 0.0).then_some(*n as usize)),
        Some(other) => {
            let key = column_text(other).to_string_lossy();
            let at = key.parse::<usize>().ok().filter(|at| at.to_string() == key);
            // `current + 1` joins the two as text.
            (to_number(&format!("{key}1")) - 1.0, at)
        }
        None => (f64::NAN, None),
    };
    let milestone = at.and_then(|at| ladder.get(at));
    snapshot.id = match row.get("id") {
        Some(Value::Null) | None => "null".to_owned(),
        Some(id) => column_text(id).to_string_lossy(),
    };
    snapshot.milestone_index = index;
    snapshot.milestone_count = ladder.len();
    snapshot.milestone_title = milestone.and_then(|m| m.get("title")).cloned();
    snapshot.milestone_status = milestone.and_then(|m| m.get("status")).cloned();
    snapshot.updated_at = match row.get("updated_at") {
        Some(Value::Number(n)) => *n,
        Some(other) => to_number(&column_text(other).to_string_lossy()),
        None => snapshot.updated_at,
    };
    snapshot.last_error = row
        .get("last_error")
        .filter(|v| !matches!(v, Value::Null))
        .cloned();
    snapshot
}

/// `String(column)`: a blob is the `Buffer`'s bytes read as UTF-8.
fn column_text(value: &Value) -> JsString {
    column_start(value, usize::MAX)
}

/// `String(column.slice(0, cut))`: of a blob that many bytes.
fn column_start(value: &Value, cut: usize) -> JsString {
    match value {
        Value::String(text) => text.slice(0, i64::try_from(cut).ok()),
        Value::Number(n) => number_to_string(*n).as_str().into(),
        other => {
            let bytes = other
                .get("data")
                .and_then(Value::as_array)
                .unwrap_or_default();
            let bytes: Vec<u8> = bytes
                .iter()
                .take(cut)
                .filter_map(Value::as_number)
                .map(|b| b as u8)
                .collect();
            String::from_utf8_lossy(&bytes).as_ref().into()
        }
    }
}

pub fn snapshot_of(c: &Campaign) -> CampaignSnapshot {
    let at = c.current_milestone;
    let milestone = (at >= 0.0 && at.fract() == 0.0)
        .then(|| c.milestones.get(at as usize))
        .flatten();
    CampaignSnapshot {
        id: c.id.clone(),
        state: c.state.as_str().to_owned(),
        project_root: c.project_root.clone(),
        milestone_index: at,
        milestone_count: c.milestones.len(),
        milestone_title: milestone.map(|m| m.spec.title.clone().into()),
        milestone_status: milestone.map(|m| m.status.as_str().into()),
        updated_at: c.updated_at,
        last_error: c.last_error.clone().map(Value::from),
        auto_revive_at: c.auto_revive_at,
    }
}

/// A line made of texts.
fn line(parts: &[&JsString]) -> JsString {
    JsString::from_units(
        parts
            .iter()
            .flat_map(|p| p.units().iter().copied())
            .collect(),
    )
}

fn text(s: impl AsRef<str>) -> JsString {
    s.as_ref().into()
}

/// `value.replace(/\s+/g, " ")`.
fn collapse_spaces(value: &JsString) -> JsString {
    let mut out: Vec<u16> = Vec::new();
    let mut in_space = false;
    for &unit in value.units() {
        let space = char::from_u32(u32::from(unit)).is_some_and(is_js_space);
        if !space {
            out.push(unit);
        } else if !in_space {
            out.push(u16::from(b' '));
        }
        in_space = space;
    }
    JsString::from_units(out)
}

/// ` — <error cut>` where there is one; an empty blob is one too.
fn dashed_error(error: Option<&Value>) -> JsString {
    match error.filter(|e| json::truthy(e)) {
        Some(error) => line(&[&text(" — "), &column_start(error, 120)]),
        None => text(""),
    }
}

/// `Number(value)`.
fn number_of(value: Option<&Value>) -> Result<f64, JsError> {
    Ok(match value {
        Some(Value::Number(n)) => *n,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Null) => 0.0,
        Some(Value::Undefined) | None => f64::NAN,
        Some(other) => to_number(&text_of(other)?.to_string_lossy()),
    })
}

/// What rendering throws: a record that cannot be described.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error(transparent)]
    Update(#[from] UpdateError),
    #[error("{}", .0.message)]
    Js(#[from] JsError),
}

pub fn render_status_report(r: &StatusReport) -> Result<Vec<JsString>, RenderError> {
    let mut lines: Vec<JsString> = Vec::new();
    let now = r.now;

    if r.health.reachable {
        let status = match &r.health.status {
            Some(value) => text_of(value)?,
            None => "unknown".into(),
        };
        let up = r
            .health
            .uptime_seconds
            .map(|s| text(format!(" (up {})", describe_span(s * 1000.0))))
            .unwrap_or_else(|| text(""));
        lines.push(line(&[&text("Health: "), &status, &up]));
    } else {
        let detail = match r.health.detail.as_ref().filter(|d| !d.is_empty()) {
            Some(detail) => line(&[&text(" — "), detail]),
            None => text(""),
        };
        lines.push(line(&[&text("Health: unreachable"), &detail]));
    }

    let providers = &r.providers;
    if !providers.readable {
        lines.push(text(format!(
            "Providers: {} not readable — no bench record",
            providers.path
        )));
    } else if providers.benched.is_empty() {
        lines.push(text(format!(
            "Providers: no bench in effect ({} tracked)",
            providers.total
        )));
    } else {
        lines.push(text(format!(
            "Providers benched ({} of {}):",
            providers.benched.len(),
            providers.total
        )));
        for b in &providers.benched {
            let error = if b.last_error.is_empty() {
                text("")
            } else {
                line(&[
                    &text(" — "),
                    &collapse_spaces(&b.last_error).slice(0, Some(100)),
                ])
            };
            let failures = number_to_string(b.consecutive_failures);
            let plural = if b.consecutive_failures == 1.0 {
                ""
            } else {
                "s"
            };
            let when = describe_when(b.cooldown_until, now);
            lines.push(line(&[
                &text("- "),
                &text_of(&b.name)?,
                &text(": "),
                &b.status,
                &text(format!(", {failures} failure{plural}, retry {when}")),
                &error,
            ]));
        }
    }

    for (name, c) in r.ceilings.iter() {
        let member = |key: &str| c.as_object().and_then(|o| o.get(key));
        let shown = |key: &str| member(key).map_or(Ok("undefined".into()), text_of);
        lines.push(line(&[
            &text("Context ceiling learned: "),
            name,
            &text(" answers below "),
            &shown("observedTokens")?,
            &text(" tokens — planning at "),
            &shown("ceiling")?,
            &text(format!(
                " ({})",
                describe_ago(now - number_of(member("learnedAt"))?)
            )),
        ]));
    }

    let campaigns = &r.campaigns;
    if !campaigns.readable {
        lines.push(text(format!("Campaign: {} not readable", campaigns.path)));
    } else {
        let lists = &campaigns.lists;
        if lists.active.is_empty() {
            lines.push(text("Campaign: none active"));
        }
        for c in &lists.active {
            lines.push(line(&[
                &text(format!("Campaign {}: ", c.id)),
                &describe_campaign(c, now)?,
            ]));
        }
        for c in &lists.awaiting_revive {
            let when = describe_when(c.auto_revive_at.unwrap_or(now), now);
            lines.push(line(&[
                &text(format!("Campaign {}: failed, auto-revive {when}", c.id)),
                &dashed_error(c.last_error.as_ref()),
            ]));
        }
        if lists.active.is_empty()
            && lists.awaiting_revive.is_empty()
            && let Some(c) = &lists.last_terminal
        {
            let ago = describe_ago(now - c.updated_at);
            lines.push(line(&[
                &text(format!("Last campaign {}: {} {ago}", c.id, c.state)),
                &dashed_error(c.last_error.as_ref()),
            ]));
        }
    }

    lines.push(describe_update_event(r.update.last.as_ref(), now)?);
    if let Some(hold) = &r.update.hold {
        lines.push(describe_update_hold(hold, now)?);
    }
    Ok(lines)
}

fn describe_campaign(c: &CampaignSnapshot, now: f64) -> Result<JsString, JsError> {
    let shown = |value: &Option<Value>, before: &str, after: &str| {
        let value = value.as_ref().filter(|v| json::truthy(v));
        value.map_or(Ok(text("")), |v| {
            Ok(line(&[&text(before), &text_of(v)?, &text(after)]))
        })
    };
    let place = if c.milestone_count > 0 {
        let count = c.milestone_count as f64;
        // `Math.min` keeps a `NaN`.
        let next = c.milestone_index + 1.0;
        let index = if next.is_nan() { next } else { next.min(count) };
        let title = shown(&c.milestone_title, " \"", "\"")?;
        let status = shown(&c.milestone_status, " (", ")")?;
        line(&[
            &text(format!(
                "milestone {}/{}",
                number_to_string(index),
                c.milestone_count
            )),
            &title,
            &status,
        ])
    } else {
        text("no milestones yet")
    };
    Ok(line(&[
        &text(format!("{}, ", c.state)),
        &place,
        &text(format!(", updated {}", describe_ago(now - c.updated_at))),
    ]))
}
