//! One reader per database: `campaigns.db`, the owner's messages in `tasks.db`, `learning.db`.

use std::collections::HashSet;

use sb_js::JsString;
use sb_js::json::{Object, Value, parse_js};

use super::js::{
    ScoreError, as_string, column_number, column_template, is_record, is_str, js, nullish, prop,
    strict_eq,
};
use super::sqlite_ro::{Source, columns_of, count_of, has_table, unreadable};
use super::verdict::{Check, holds, unmeasured};
use super::{UNGATED_KINDS, cli::iso_of, cli::plural};
use crate::scripts::eval::north_star_scorecard::platform::OUT_OF_SCOPE_STATUSES;

/// `inScope`: a ledger row that is neither left out nor disclosed only.
#[must_use]
pub fn in_scope(row: &Value) -> bool {
    !OUT_OF_SCOPE_STATUSES
        .iter()
        .any(|s| is_str(prop(row, "status"), s))
        && !UNGATED_KINDS.iter().any(|k| is_str(prop(row, "kind"), k))
}

/// `owner` only, as production reads it: absent means queued. `Value::Null` for none.
#[must_use]
pub fn owner_of(row: &Value) -> Value {
    match as_string(prop(row, "owner")) {
        Some(owner) if !owner.is_empty() => Value::String(owner.clone()),
        _ => Value::Null,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedgerState {
    Absent,
    Readable,
    Unreadable,
}

#[derive(Clone, Debug)]
pub struct Campaign {
    pub id: Value,
    pub chat_id: Value,
    pub project_root: Value,
    pub state: Value,
    pub started_from: Option<JsString>,
    /// The approved GDD the ledger was read from: criterion G's platform claims.
    pub gdd_text: Option<JsString>,
    pub milestones: Vec<Value>,
    pub created_at: f64,
    pub updated_at: f64,
    pub delivery_reported: bool,
    /// `Value::Null` when unset.
    pub scope_gate_since: Value,
    /// The parsed ledger, set when it is readable.
    pub ledger: Value,
    pub rows: Vec<Value>,
    pub ledger_state: LedgerState,
}

impl Campaign {
    /// `${campaign.id}`.
    pub fn name(&self) -> Result<JsString, ScoreError> {
        column_template(&self.id)
    }
}

/// `parseJson(raw).value`: `Undefined` when it is not text or does not parse.
fn parse_value(raw: &Value) -> Value {
    as_string(raw)
        .and_then(|text| parse_js(text).ok())
        .unwrap_or(Value::Undefined)
}

fn column<'a>(row: &'a Object, name: &str) -> &'a Value {
    const NONE: &Value = &Value::Undefined;
    row.get(name).unwrap_or(NONE)
}

fn records(value: &Value) -> Vec<Value> {
    value
        .as_array()
        .unwrap_or_default()
        .iter()
        .filter(|v| is_record(v))
        .cloned()
        .collect()
}

/// A text column that holds more than white space.
fn written(value: &Value) -> Option<JsString> {
    as_string(value)
        .filter(|s| !sb_js::trim_units(s.units()).is_empty())
        .cloned()
}

fn to_campaign(row: &Object) -> Result<Campaign, ScoreError> {
    let ms = column(row, "milestones_json");
    let ms = if nullish(ms) {
        Value::Array(Vec::new())
    } else {
        parse_value(ms)
    };
    let mut ledger = Value::Null;
    let mut rows = Vec::new();
    let mut ledger_state = LedgerState::Absent;
    let requirements = column(row, "requirements_json");
    if written(requirements).is_some() {
        let parsed = parse_value(requirements);
        if is_record(&parsed) && prop(&parsed, "rows").as_array().is_some() {
            rows = records(prop(&parsed, "rows"));
            ledger = parsed;
            ledger_state = LedgerState::Readable;
        } else {
            ledger_state = LedgerState::Unreadable;
        }
    }
    let reported = column(row, "delivery_reported");
    let since = column(row, "scope_gate_since");
    Ok(Campaign {
        id: column(row, "id").clone(),
        chat_id: column(row, "chat_id").clone(),
        project_root: column(row, "project_root").clone(),
        state: column(row, "state").clone(),
        started_from: as_string(column(row, "started_from"))
            .filter(|s| !s.is_empty())
            .cloned(),
        gdd_text: written(column(row, "gdd_text")),
        milestones: records(&ms),
        created_at: column_number(column(row, "created_at"))?,
        updated_at: column_number(column(row, "updated_at"))?,
        delivery_reported: !nullish(reported) && column_number(reported)? == 1.0,
        scope_gate_since: if nullish(since) {
            Value::Null
        } else {
            since.clone()
        },
        ledger,
        rows,
        ledger_state,
    })
}

#[derive(Clone, Debug)]
pub struct Judgement {
    pub campaign_id: Value,
    pub milestone_id: Value,
    pub mode: Value,
    pub green: bool,
    pub basis: Value,
    pub revision: Value,
    pub input: Value,
}

#[derive(Clone, Debug)]
pub struct Store {
    /// Every campaign, oldest first.
    pub all: Vec<Campaign>,
    /// The places in `all` of the campaigns scored.
    scored: Vec<usize>,
    /// `None` without a `campaign_judgements` table.
    pub judgements: Option<Vec<Judgement>>,
    pub has_ledger_column: bool,
    pub has_assumption_store: bool,
}

impl Store {
    /// `store.campaigns`: all, or the one `--campaign` names.
    #[must_use]
    pub fn campaigns(&self) -> Vec<&Campaign> {
        self.scored
            .iter()
            .filter_map(|&i| self.all.get(i))
            .collect()
    }
}

/// The store, or why `campaigns.db` is not one.
pub fn read_campaign_store(
    src: &Source,
    db: &sb_sqlite::Connection,
    campaign_filter: Option<&str>,
) -> Result<Result<Store, String>, ScoreError> {
    if !has_table(db, "campaigns")? {
        return Ok(Err(format!("{} has no campaigns table", src.shown_path())));
    }
    let columns = columns_of(db, "campaigns")?;
    let sql = "SELECT * FROM campaigns ORDER BY created_at, id";
    let all = sb_sqlite::all(db, sql, &[])?
        .iter()
        .map(to_campaign)
        .collect::<Result<Vec<_>, _>>()?;
    let wanted = campaign_filter.filter(|f| !f.is_empty());
    let scored = all
        .iter()
        .enumerate()
        .filter(|(_, c)| wanted.is_none_or(|id| is_str(&c.id, id)))
        .map(|(i, _)| i)
        .collect();
    let judgements = if has_table(db, "campaign_judgements")? {
        let sql = "SELECT campaign_id, milestone_id, at, mode, green, basis, revision, input_json FROM campaign_judgements ORDER BY seq";
        let mut out = Vec::new();
        for r in sb_sqlite::all(db, sql, &[])? {
            let basis = column(&r, "basis");
            out.push(Judgement {
                campaign_id: column(&r, "campaign_id").clone(),
                milestone_id: column(&r, "milestone_id").clone(),
                mode: column(&r, "mode").clone(),
                green: column_number(column(&r, "green"))? == 1.0,
                basis: if nullish(basis) {
                    Value::Null
                } else {
                    basis.clone()
                },
                revision: column(&r, "revision").clone(),
                input: parse_value(column(&r, "input_json")),
            });
        }
        Some(out)
    } else {
        None
    };
    let has = |name: &str| columns.iter().any(|c| c == name);
    Ok(Ok(Store {
        has_ledger_column: has("requirements_json"),
        has_assumption_store: has("assumptions_json") || has_table(db, "campaign_assumptions")?,
        all,
        scored,
        judgements,
    }))
}

/// Whether the scope gate, in mode `on`, judged this milestone green on a proven basis; else
/// why not.
pub fn gate_proof<'a>(
    store: &'a Store,
    campaign: &Campaign,
    milestone: &Value,
) -> Result<Result<&'a Judgement, JsString>, ScoreError> {
    let Some(judgements) = &store.judgements else {
        return Ok(Err(js!["no campaign_judgements table"]));
    };
    let latest = judgements.iter().rfind(|j| {
        strict_eq(&j.campaign_id, &campaign.id)
            && strict_eq(&j.milestone_id, prop(milestone, "id"))
            && is_str(&j.mode, "on")
    });
    Ok(match latest {
        None => Err(js!["never judged in mode on"]),
        Some(j) if !j.green => Err(js!["its latest on-mode judgement is red"]),
        Some(j) if !is_str(&j.basis, "proven") => {
            let basis = if nullish(&j.basis) {
                js!["unrecorded"]
            } else {
                column_template(&j.basis)?
            };
            Err(js!["green on a ", basis, " basis"])
        }
        Some(j) => Ok(j),
    })
}

#[must_use]
pub fn green_milestones(campaign: &Campaign) -> Vec<&Value> {
    campaign
        .milestones
        .iter()
        .filter(|m| is_str(prop(m, "status"), "green"))
        .collect()
}

/// Owner messages in the campaign's chat between its start and `end_ms`, or why they cannot be
/// counted.
pub fn owner_messages(
    tasks: &Source,
    campaign: &Campaign,
    end_ms: f64,
) -> Result<Check, ScoreError> {
    let Some(db) = &tasks.db else {
        return Ok(unmeasured(
            format!("owner messages: {}", tasks.cause_text()).as_str(),
        ));
    };
    if !has_table(db, "tasks")? {
        let text = format!("owner messages: {} has no tasks table", tasks.shown_path());
        return Ok(unmeasured(text.as_str()));
    }
    if !columns_of(db, "tasks")?.iter().any(|c| c == "campaign_id") {
        return Ok(unmeasured(
            "owner messages: tasks.db has no campaign_id column, so the campaign's own tasks cannot be told from the owner's",
        ));
    }
    let counted = (|| {
        let linked = count_of(
            db,
            "SELECT count(*) FROM tasks WHERE campaign_id = ?",
            std::slice::from_ref(&campaign.id),
        )?;
        if linked == 0.0 {
            return Ok::<_, ScoreError>((linked, 0.0));
        }
        let owner = count_of(
            db,
            "SELECT count(*) FROM tasks WHERE chat_id = ? AND parent_id IS NULL AND campaign_id IS NULL
         AND COALESCE(origin, 'user') = 'user' AND created_at > ? AND created_at <= ?",
            &[
                campaign.chat_id.clone(),
                Value::Number(campaign.created_at),
                Value::Number(end_ms),
            ],
        )?;
        Ok((linked, owner))
    })();
    let (linked, owner) = match counted {
        Ok(counts) => counts,
        Err(error) => {
            let text = format!("owner messages: {}", unreadable(tasks, &error));
            return Ok(unmeasured(text.as_str()));
        }
    };
    if linked == 0.0 {
        // Sprint tasks written before tasks carried their campaign look exactly like messages
        // the owner typed; counting them would invent interventions.
        return Ok(unmeasured(js![
            "owner messages: no task in tasks.db is linked to ",
            campaign.name()?,
            ", so its sprint tasks cannot be told from the owner's messages"
        ]));
    }
    let text = js![
        plural(owner, "owner message", None),
        " in the campaign's chat between its start and ",
        iso_of(&Value::Number(end_ms))?,
        " (",
        linked,
        " tasks linked to it)"
    ];
    Ok(holds(owner == 0.0, text))
}

/// The first cause each part of `learning.db` was not read for.
#[derive(Clone, Debug, Default)]
pub struct Causes {
    pub retrievals: Option<String>,
    pub exposures: Option<String>,
    pub lessons: Option<String>,
    pub tools: Option<String>,
    pub provenance: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Learning {
    pub tables: HashSet<&'static str>,
    pub causes: Causes,
    /// `{ n, anything, loaded, first, last }`.
    pub retrievals: Object,
    /// `{ n, insights }`.
    pub rollup: Object,
    pub exposures: f64,
    pub later_exposures: f64,
    pub unprovenanced_exposures: f64,
    pub credits: f64,
    pub instincts: f64,
    pub milestone_lessons: f64,
    /// Tool name to `{ calls, ok }`.
    pub tools: Object,
    /// `{ first, last }`.
    pub tool_window: Object,
}

fn object(entries: &[(&str, Value)]) -> Object {
    let mut out = Object::new();
    for (key, value) in entries {
        out.insert(*key, value.clone());
    }
    out
}

/// Each part is read on its own, so a table of another shape makes that part not measured and
/// leaves the others standing.
fn part<T>(
    src: &Source,
    cause: &mut Option<String>,
    read: Result<T, ScoreError>,
    fallback: T,
) -> T {
    read.unwrap_or_else(|error| {
        cause.get_or_insert_with(|| unreadable(src, &error));
        fallback
    })
}

pub fn read_learning(src: &Source, db: &sb_sqlite::Connection) -> Result<Learning, ScoreError> {
    let mut tables = HashSet::new();
    let mut has = |name: &'static str| -> Result<bool, ScoreError> {
        let there = has_table(db, name)?;
        if there {
            tables.insert(name);
        }
        Ok(there)
    };
    let mut causes = Causes::default();
    let zero = Value::Number(0.0);
    let first_row = |sql: &str| -> Result<Object, ScoreError> {
        Ok(sb_sqlite::get(db, sql, &[])?.unwrap_or_default())
    };
    let count = |sql: &str| count_of(db, sql, &[]);
    // Raw rows older than the retention period are folded into a per-day rollup and deleted, so
    // both are read.
    let read = (|| {
        if !has("retrieval_metrics")? {
            return Ok(object(&[
                ("n", zero.clone()),
                ("anything", zero.clone()),
                ("loaded", zero.clone()),
                ("first", Value::Null),
                ("last", Value::Null),
            ]));
        }
        let loaded = if columns_of(db, "retrieval_metrics")?
            .iter()
            .any(|c| c == "candidates_loaded")
        {
            "COALESCE(sum(candidates_loaded), 0)"
        } else {
            "NULL"
        };
        first_row(&format!(
            "SELECT count(*) AS n, COALESCE(sum(insights_returned > 0), 0) AS anything,
                 {loaded} AS loaded,
                 min(recorded_at) AS first, max(recorded_at) AS last
               FROM retrieval_metrics"
        ))
    })();
    let fallback = object(&[
        ("n", zero.clone()),
        ("anything", zero.clone()),
        ("loaded", Value::Null),
        ("first", Value::Null),
        ("last", Value::Null),
    ]);
    let retrievals = part(src, &mut causes.retrievals, read, fallback);
    let none_rolled = object(&[("n", zero.clone()), ("insights", zero.clone())]);
    let read = (|| {
        if !has("retrieval_metrics_rollup")? {
            return Ok(none_rolled.clone());
        }
        first_row(
            "SELECT COALESCE(sum(retrievals), 0) AS n, COALESCE(sum(insights_returned_sum), 0) AS insights FROM retrieval_metrics_rollup",
        )
    })();
    let rollup = part(src, &mut causes.retrievals, read, none_rolled.clone());
    let read = (|| {
        Ok(if has("instinct_exposure_log")? {
            count("SELECT count(*) FROM instinct_exposure_log")?
        } else {
            0.0
        })
    })();
    let exposures = part(src, &mut causes.exposures, read, 0.0);
    // A lesson changes a LATER run: the instinct existed before it was shown, and the run it was
    // shown to is not the one that minted it. Only a recorded origin can say that.
    let mut later_exposures = 0.0;
    let mut unprovenanced_exposures = 0.0;
    let exposed = tables.contains("instinct_exposure_log");
    let mut has = |name: &'static str| -> Result<bool, ScoreError> {
        let there = has_table(db, name)?;
        if there {
            tables.insert(name);
        }
        Ok(there)
    };
    if exposed && has("instincts")? {
        if !columns_of(db, "instincts")?
            .iter()
            .any(|c| c == "origin_session_id")
        {
            causes.provenance = Some(
                "lesson provenance not recorded: instincts has no origin_session_id column"
                    .to_owned(),
            );
        } else {
            let read = (|| -> Result<(), ScoreError> {
                later_exposures = count(
                    "SELECT count(*) FROM instinct_exposure_log e JOIN instincts i ON i.id = e.instinct_id
             WHERE i.created_at < e.shown_at AND i.origin_session_id IS NOT NULL AND i.origin_session_id <> e.session_id",
                )?;
                unprovenanced_exposures = count(
                    "SELECT count(*) FROM instinct_exposure_log e LEFT JOIN instincts i ON i.id = e.instinct_id
             WHERE i.id IS NULL OR i.origin_session_id IS NULL",
                )?;
                Ok(())
            })();
            part(src, &mut causes.provenance, read, ());
        }
    }
    let read = (|| {
        Ok(if has("instinct_credit_log")? {
            count("SELECT count(*) FROM instinct_credit_log")?
        } else {
            0.0
        })
    })();
    let credits = part(src, &mut causes.lessons, read, 0.0);
    let read = (|| {
        Ok(if has("instincts")? {
            count("SELECT count(*) FROM instincts")?
        } else {
            0.0
        })
    })();
    let instincts = part(src, &mut causes.lessons, read, 0.0);
    let observations = has("observations")?;
    let read = if tables.contains("instincts") {
        count(
            "SELECT count(*) FROM instincts WHERE tags LIKE '%milestone%' OR tags LIKE '%campaign%'",
        )
    } else {
        Ok(0.0)
    };
    let milestone_lessons = part(src, &mut causes.lessons, read, 0.0);
    let mut tools = Object::new();
    let mut tool_window = object(&[("first", Value::Null), ("last", Value::Null)]);
    if observations {
        let read = (|| -> Result<(), ScoreError> {
            let mut found = Object::new();
            let sql = "SELECT tool_name, count(*) AS calls, COALESCE(sum(success = 1), 0) AS ok FROM observations
             WHERE tool_name IN ('unity_build_player', 'unity_run_player', 'unity_playthrough') GROUP BY tool_name";
            for r in sb_sqlite::all(db, sql, &[])? {
                let mut entry = Object::new();
                entry.insert("calls", column_number(column(&r, "calls"))?);
                entry.insert("ok", column_number(column(&r, "ok"))?);
                found.insert(
                    column_template(column(&r, "tool_name"))?,
                    Value::Object(entry),
                );
            }
            tool_window = first_row(
                "SELECT min(timestamp) AS first, max(timestamp) AS last, count(*) AS n FROM observations",
            )?;
            tools = found;
            Ok(())
        })();
        part(src, &mut causes.tools, read, ());
    }
    Ok(Learning {
        tables,
        causes,
        retrievals,
        rollup,
        exposures,
        later_exposures,
        unprovenanced_exposures,
        credits,
        instincts,
        milestone_lessons,
        tools,
        tool_window,
    })
}
