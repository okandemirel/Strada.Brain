//! `agents/providers/selection/model-roster.ts`: what probing has learned about each (seat,
//! model). It holds no model list of its own: only results, attempts, retry times and the
//! verdicts on the work each did.

use std::cell::RefCell;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::{Meta, get_logger_safe};
use sb_sqlite::{Connection, Db, DbError, Handle, SqliteProfile};

use super::model_facts::feed_model_id;
use crate::agents::providers::dynamic_profile_persistence::db_error;
use crate::agents::providers::js_value::{is_nullish, to_number, to_text};
use crate::agents::providers::ordered::Map;
use crate::agents::providers::provider_identity::is_chain_name;

pub trait ModelRoster {
    fn benched_until(&self, seat: &str, model: &str, now: f64) -> Result<Option<f64>, AppError>;
    fn bench(
        &self,
        seat: &str,
        model: &str,
        ms: f64,
        reason: &str,
        now: f64,
    ) -> Result<f64, AppError>;
    fn strike(
        &self,
        seat: &str,
        model: &str,
        reason: &str,
        now: f64,
    ) -> Result<Option<f64>, AppError>;
    fn clear_strikes(&self, seat: &str, model: &str) -> Result<(), AppError>;
}

/// What one probe established. `response_format` is absent when the probe did not get that far.
#[derive(Clone, Debug, PartialEq)]
pub enum ProbeVerdict {
    Passed {
        response_format: Option<bool>,
    },
    Rejected {
        failed_check: ProbeCheck,
        reason: JsString,
        response_format: Option<bool>,
    },
    Unmeasured {
        reason: JsString,
        response_format: Option<bool>,
    },
}

impl ProbeVerdict {
    pub fn state(&self) -> &'static str {
        match self {
            ProbeVerdict::Passed { .. } => "passed",
            ProbeVerdict::Rejected { .. } => "rejected",
            ProbeVerdict::Unmeasured { .. } => "unmeasured",
        }
    }

    pub fn response_format(&self) -> Option<bool> {
        match self {
            ProbeVerdict::Passed { response_format }
            | ProbeVerdict::Rejected {
                response_format, ..
            }
            | ProbeVerdict::Unmeasured {
                response_format, ..
            } => *response_format,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeCheck {
    Answers,
    Tool,
    Structured,
    Csharp,
}

impl ProbeCheck {
    pub fn as_str(self) -> &'static str {
        match self {
            ProbeCheck::Answers => "answers",
            ProbeCheck::Tool => "tool",
            ProbeCheck::Structured => "structured",
            ProbeCheck::Csharp => "csharp",
        }
    }
}

/// `state` and `failed_check` keep whatever text a database holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RosterRow {
    pub seat: String,
    pub model: String,
    pub state: String,
    pub failed_check: Option<String>,
    pub reason: Option<JsString>,
    pub response_format: Option<bool>,
    /// Probes ever started.
    pub attempts: f64,
    /// "Not measured" results in a row.
    pub failures: f64,
    pub first_seen_at: f64,
    pub probed_at: Option<f64>,
    pub next_attempt_at: Option<f64>,
    /// Set while the seat's list does not name the model.
    pub gone_at: Option<f64>,
}

pub const DAY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
/// A rejection was paid for, so it is not repeated freely.
const REJECTED_RETRY_MS: f64 = 30.0 * DAY_MS;
/// Not measured: 1, 2, 4 days; after the fourth in a row, 30.
const UNMEASURED_RETRY_DAYS: [f64; 4] = [1.0, 2.0, 4.0, 30.0];

/// One run's verdict on one (seat, model) for one kind of work.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VerdictRow {
    pub seat: String,
    pub model: String,
    pub kind: String,
    pub run: String,
    pub success: bool,
    pub at: f64,
}

/// Three empty answers in a row bench a model; each one after that doubles the bench.
const STRIKES_TO_BENCH: f64 = 3.0;
const FIRST_STRIKE_BENCH_MS: f64 = 60.0 * 60.0 * 1000.0;

const TABLES: &str = "
      CREATE TABLE IF NOT EXISTS roster (
        seat TEXT NOT NULL, model TEXT NOT NULL, state TEXT NOT NULL,
        failed_check TEXT, reason TEXT, response_format INTEGER,
        attempts INTEGER NOT NULL, failures INTEGER NOT NULL,
        first_seen_at INTEGER NOT NULL, probed_at INTEGER, next_attempt_at INTEGER, gone_at INTEGER,
        PRIMARY KEY (seat, model)
      );
      CREATE TABLE IF NOT EXISTS probe_attempts (at INTEGER NOT NULL, seat TEXT NOT NULL, model TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS benches (
        seat TEXT NOT NULL, model TEXT NOT NULL, until INTEGER NOT NULL, strikes INTEGER NOT NULL, reason TEXT NOT NULL,
        PRIMARY KEY (seat, model)
      );
      CREATE TABLE IF NOT EXISTS verdicts (
        seat TEXT NOT NULL, model TEXT NOT NULL, kind TEXT NOT NULL, run TEXT NOT NULL,
        success INTEGER NOT NULL, at INTEGER NOT NULL,
        PRIMARY KEY (seat, model, kind, run)
      );
    ";

fn key(seat: &str, model: &str) -> String {
    format!("{seat}\u{0}{}", feed_model_id(seat, model))
}

fn row_of(columns: &Object) -> RosterRow {
    let column = |name| columns.get(name).cloned().unwrap_or(Value::Undefined);
    let text = |name| to_text(&column(name)).to_string_lossy();
    let stated = |name| {
        let value = column(name);
        (!is_nullish(&value)).then_some(value)
    };
    let number = |name| to_number(&column(name));
    RosterRow {
        seat: text("seat"),
        model: text("model"),
        state: text("state"),
        failed_check: stated("failed_check").map(|_| text("failed_check")),
        reason: stated("reason").map(|value| to_text(&value)),
        response_format: match column("response_format") {
            Value::Null => None,
            value => Some(value == Value::Number(1.0)),
        },
        attempts: number("attempts"),
        failures: number("failures"),
        first_seen_at: number("first_seen_at"),
        probed_at: stated("probed_at").map(|_| number("probed_at")),
        next_attempt_at: stated("next_attempt_at").map(|_| number("next_attempt_at")),
        gone_at: stated("gone_at").map(|_| number("gone_at")),
    }
}

fn optional_text(value: Option<&str>) -> Value {
    value.map_or(Value::Null, Value::from)
}

fn optional_number(value: Option<f64>) -> Value {
    value.map_or(Value::Null, Value::Number)
}

/// The store behind [`ModelRoster`]. The rows also live in memory: they are read on every
/// request a provider builds.
pub struct ModelRosterStore {
    db: Db,
    connection: RefCell<Option<Handle>>,
    rows: RefCell<Map<String, RosterRow>>,
}

impl ModelRosterStore {
    pub fn new(db: Db, db_path: &str) -> Result<Self, AppError> {
        if db_path != ":memory:" {
            sb_sqlite::make_dirs(&sb_js::path::dirname(db_path)).map_err(db_error)?;
        }
        let connection = db.open(db_path).map_err(db_error)?;
        let name = sb_js::trim(db_path).to_owned();
        let home = sb_sqlite::current_strada_home();
        let stored = db
            .with(&connection, move |c| {
                sb_sqlite::configure_sqlite_pragmas(c, &name, SqliteProfile::Preferences, &home)?;
                sb_sqlite::exec(c, TABLES)?;
                sb_sqlite::all(c, "SELECT * FROM roster", &[])
            })
            .map_err(db_error)?;
        let mut rows = Map::default();
        for columns in &stored {
            let row = row_of(columns);
            rows.set(key(&row.seat, &row.model), row);
        }
        Ok(Self {
            db,
            connection: RefCell::new(Some(connection)),
            rows: RefCell::new(rows),
        })
    }

    fn with<R: Send + 'static>(
        &self,
        run: impl FnOnce(&Connection) -> Result<R, DbError> + Send + 'static,
    ) -> Result<R, AppError> {
        let connection = self.connection.borrow();
        let Some(connection) = connection.as_ref() else {
            let mut thrown = AppError::new("The database connection is not open");
            thrown.name = "TypeError".to_owned();
            return Err(thrown);
        };
        self.db.with(connection, run).map_err(db_error)
    }

    fn run(&self, sql: &'static str, params: Vec<Value>) -> Result<(), AppError> {
        self.with(move |c| sb_sqlite::run(c, sql, &params).map(drop))
    }

    /// `db.transaction(body)()`.
    fn transaction(&self, body: impl FnOnce() -> Result<(), AppError>) -> Result<(), AppError> {
        self.with(|c| sb_sqlite::exec(c, "BEGIN"))?;
        let done = body().and_then(|()| self.with(|c| sb_sqlite::exec(c, "COMMIT")));
        if done.is_err() {
            self.with(|c| {
                if c.is_autocommit() {
                    Ok(())
                } else {
                    sb_sqlite::exec(c, "ROLLBACK")
                }
            })?;
        }
        done
    }

    pub fn get(&self, seat: &str, model: &str) -> Option<RosterRow> {
        self.rows.borrow().get(&key(seat, model)).cloned()
    }

    pub fn list(&self) -> Vec<RosterRow> {
        self.rows
            .borrow()
            .iter()
            .map(|(_, row)| row.clone())
            .collect()
    }

    /// Whether a probe established that this (seat, model) takes `response_format`.
    pub fn response_format(&self, seat: &str, model: &str) -> Option<bool> {
        self.get(seat, model).and_then(|row| row.response_format)
    }

    pub fn set_response_format(&self, seat: &str, model: &str, on: bool) -> Result<(), AppError> {
        match self.get(seat, model) {
            Some(row) if row.response_format != Some(on) => self.save(RosterRow {
                response_format: Some(on),
                ..row
            }),
            _ => Ok(()),
        }
    }

    /// Bring one seat up to date with its served list: new models are found, unlisted ones gone.
    pub fn sync(&self, seat: &str, models: &[String], now: f64) -> Result<(), AppError> {
        let listed: std::collections::HashSet<String> =
            models.iter().map(|model| key(seat, model)).collect();
        let mut found: Vec<String> = Vec::new();
        let mut gone: Vec<String> = Vec::new();
        self.transaction(|| {
            for model in models {
                match self.get(seat, model) {
                    None => {
                        self.save(RosterRow {
                            seat: seat.to_owned(),
                            model: model.clone(),
                            state: "found".to_owned(),
                            first_seen_at: now,
                            ..RosterRow::default()
                        })?;
                        found.push(model.clone());
                    }
                    Some(row) if row.gone_at.is_some() => {
                        self.save(RosterRow {
                            gone_at: None,
                            ..row
                        })?;
                        found.push(model.clone());
                    }
                    Some(_) => {}
                }
            }
            for row in self.list() {
                if row.seat == seat
                    && row.gone_at.is_none()
                    && !listed.contains(&key(seat, &row.model))
                {
                    let model = row.model.clone();
                    self.save(RosterRow {
                        gone_at: Some(now),
                        ..row
                    })?;
                    gone.push(model);
                }
            }
            Ok(())
        })?;
        for (message, models) in [("Models found", found), ("Models gone", gone)] {
            if models.is_empty() {
                continue;
            }
            let mut meta = Meta::new();
            meta.insert("seat", seat);
            meta.insert("count", models.len() as f64);
            meta.insert(
                "models",
                Value::Array(
                    models
                        .iter()
                        .take(20)
                        .map(|m| Value::from(m.as_str()))
                        .collect(),
                ),
            );
            let _ = get_logger_safe().info(message, Some(meta));
        }
        Ok(())
    }

    /// A probe is about to make its first call: it counts against the day whatever happens next.
    pub fn start_attempt(&self, seat: &str, model: &str, now: f64) -> Result<(), AppError> {
        let row = self.get(seat, model).unwrap_or_else(|| RosterRow {
            seat: seat.to_owned(),
            model: model.to_owned(),
            state: "found".to_owned(),
            first_seen_at: now,
            ..RosterRow::default()
        });
        self.transaction(|| {
            self.run(
                "INSERT INTO probe_attempts VALUES (?, ?, ?)",
                vec![Value::Number(now), seat.into(), model.into()],
            )?;
            self.run(
                "DELETE FROM probe_attempts WHERE at < ?",
                vec![Value::Number(now - REJECTED_RETRY_MS)],
            )?;
            let attempts = row.attempts + 1.0;
            self.save(RosterRow {
                attempts,
                next_attempt_at: Some(now + DAY_MS),
                ..row
            })
        })
    }

    /// A probe the budget stopped part way: no verdict, and nothing against the model.
    pub fn release(&self, seat: &str, model: &str) -> Result<(), AppError> {
        match self.get(seat, model) {
            Some(row) => self.save(RosterRow {
                next_attempt_at: None,
                ..row
            }),
            None => Ok(()),
        }
    }

    pub fn attempts_since(&self, since: f64) -> Result<f64, AppError> {
        let row = self.with(move |c| {
            sb_sqlite::get(
                c,
                "SELECT COUNT(*) AS n FROM probe_attempts WHERE at > ?",
                &[Value::Number(since)],
            )
        })?;
        Ok(row
            .and_then(|r| r.get("n").and_then(Value::as_number))
            .unwrap_or(0.0))
    }

    pub fn record(
        &self,
        seat: &str,
        model: &str,
        verdict: &ProbeVerdict,
        now: f64,
    ) -> Result<(), AppError> {
        let Some(row) = self.get(seat, model) else {
            return Ok(());
        };
        let failures = match verdict {
            ProbeVerdict::Unmeasured { .. } => row.failures + 1.0,
            _ => 0.0,
        };
        let retry = match verdict {
            ProbeVerdict::Rejected { .. } => Some(REJECTED_RETRY_MS),
            ProbeVerdict::Unmeasured { .. } => {
                let at = failures.min(UNMEASURED_RETRY_DAYS.len() as f64) - 1.0;
                // A stored count below zero reads past the list: `undefined * DAY_MS`.
                let days = UNMEASURED_RETRY_DAYS
                    .iter()
                    .enumerate()
                    .find(|(i, _)| *i as f64 == at)
                    .map_or(f64::NAN, |(_, days)| *days);
                Some(days * DAY_MS)
            }
            ProbeVerdict::Passed { .. } => None,
        };
        let (failed_check, reason) = match verdict {
            ProbeVerdict::Rejected {
                failed_check,
                reason,
                ..
            } => (Some(failed_check.as_str().to_owned()), Some(reason.clone())),
            ProbeVerdict::Unmeasured { reason, .. } => (None, Some(reason.clone())),
            ProbeVerdict::Passed { .. } => (None, None),
        };
        let response_format = verdict.response_format().or(row.response_format);
        self.save(RosterRow {
            state: verdict.state().to_owned(),
            failed_check,
            reason,
            response_format,
            failures,
            probed_at: Some(now),
            next_attempt_at: retry.map(|retry| now + retry),
            ..row
        })
    }

    /// Replaces the run's earlier verdict of the same kind; rows older than `keep_since` go.
    pub fn record_verdict(&self, row: &VerdictRow, keep_since: f64) -> Result<(), AppError> {
        if is_chain_name(Some(&row.seat)) {
            return Ok(());
        }
        self.transaction(|| {
            self.run(
                "DELETE FROM verdicts WHERE at < ?",
                vec![Value::Number(keep_since)],
            )?;
            self.run(
                "INSERT OR REPLACE INTO verdicts VALUES (?, ?, ?, ?, ?, ?)",
                vec![
                    row.seat.as_str().into(),
                    feed_model_id(&row.seat, &row.model).into(),
                    row.kind.as_str().into(),
                    row.run.as_str().into(),
                    Value::Number(if row.success { 1.0 } else { 0.0 }),
                    Value::Number(row.at),
                ],
            )
        })
    }

    pub fn drop_verdict(&self, row: &VerdictRow) -> Result<(), AppError> {
        self.run(
            "DELETE FROM verdicts WHERE seat = ? AND model = ? AND kind = ? AND run = ?",
            vec![
                row.seat.as_str().into(),
                feed_model_id(&row.seat, &row.model).into(),
                row.kind.as_str().into(),
                row.run.as_str().into(),
            ],
        )
    }

    /// Newest first: all of them, or those of one (seat, model).
    pub fn verdicts(
        &self,
        since: f64,
        one: Option<(&str, &str)>,
    ) -> Result<Vec<VerdictRow>, AppError> {
        let mut params = vec![Value::Number(since)];
        if let Some((seat, model)) = one {
            params.push(seat.into());
            params.push(feed_model_id(seat, model).into());
        }
        let sql = format!(
            "SELECT * FROM verdicts WHERE at >= ?{} ORDER BY at DESC, rowid DESC",
            if one.is_some() {
                " AND seat = ? AND model = ?"
            } else {
                ""
            }
        );
        let rows = self.with(move |c| sb_sqlite::all(c, &sql, &params))?;
        Ok(rows
            .iter()
            .map(|row| {
                let column = |name| row.get(name).cloned().unwrap_or(Value::Undefined);
                let text = |name| to_text(&column(name)).to_string_lossy();
                VerdictRow {
                    seat: text("seat"),
                    model: text("model"),
                    kind: text("kind"),
                    run: text("run"),
                    success: column("success") == Value::Number(1.0),
                    at: to_number(&column("at")),
                }
            })
            .collect())
    }

    pub fn close(&self) {
        if let Some(connection) = self.connection.borrow_mut().take() {
            let _ = self.db.close(&connection);
        }
    }

    /// `(until, strikes)`.
    fn bench_row(&self, seat: &str, model: &str) -> Result<Option<(f64, f64)>, AppError> {
        let params = [Value::from(seat), Value::from(feed_model_id(seat, model))];
        let row = self.with(move |c| {
            sb_sqlite::get(
                c,
                "SELECT until, strikes FROM benches WHERE seat = ? AND model = ?",
                &params,
            )
        })?;
        Ok(row.map(|row| {
            let number = |name| row.get(name).map_or(f64::NAN, to_number);
            (number("until"), number("strikes"))
        }))
    }

    fn save_bench(
        &self,
        seat: &str,
        model: &str,
        until: f64,
        strikes: f64,
        reason: &str,
    ) -> Result<(), AppError> {
        self.run(
            "INSERT OR REPLACE INTO benches VALUES (?, ?, ?, ?, ?)",
            vec![
                seat.into(),
                feed_model_id(seat, model).into(),
                Value::Number(until),
                Value::Number(strikes),
                reason.into(),
            ],
        )
    }

    fn save(&self, row: RosterRow) -> Result<(), AppError> {
        self.run(
            "INSERT OR REPLACE INTO roster VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            vec![
                row.seat.as_str().into(),
                row.model.as_str().into(),
                row.state.as_str().into(),
                optional_text(row.failed_check.as_deref()),
                row.reason.clone().map_or(Value::Null, Value::String),
                optional_number(row.response_format.map(|on| if on { 1.0 } else { 0.0 })),
                Value::Number(row.attempts),
                Value::Number(row.failures),
                Value::Number(row.first_seen_at),
                optional_number(row.probed_at),
                optional_number(row.next_attempt_at),
                optional_number(row.gone_at),
            ],
        )?;
        self.rows.borrow_mut().set(key(&row.seat, &row.model), row);
        Ok(())
    }
}

/// `Math.max`, which keeps a NaN.
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

impl ModelRoster for ModelRosterStore {
    fn benched_until(&self, seat: &str, model: &str, now: f64) -> Result<Option<f64>, AppError> {
        Ok(self
            .bench_row(seat, model)?
            .map(|(until, _)| until)
            .filter(|until| *until > now))
    }

    /// A longer bench already running is kept.
    fn bench(
        &self,
        seat: &str,
        model: &str,
        ms: f64,
        reason: &str,
        now: f64,
    ) -> Result<f64, AppError> {
        let row = self.bench_row(seat, model)?;
        let until = js_max(row.map_or(0.0, |(until, _)| until), now + ms);
        self.save_bench(seat, model, until, row.map_or(0.0, |(_, s)| s), reason)?;
        Ok(until)
    }

    /// An empty answer, silence or a server error: when the bench it earned ends, if it did.
    fn strike(
        &self,
        seat: &str,
        model: &str,
        reason: &str,
        now: f64,
    ) -> Result<Option<f64>, AppError> {
        let row = self.bench_row(seat, model)?;
        let strikes = row.map_or(0.0, |(_, s)| s) + 1.0;
        let earned = if strikes < STRIKES_TO_BENCH {
            None
        } else {
            let grown = FIRST_STRIKE_BENCH_MS * (strikes - STRIKES_TO_BENCH).exp2();
            Some(now + grown.min(DAY_MS))
        };
        let until = js_max(row.map_or(0.0, |(until, _)| until), earned.unwrap_or(0.0));
        self.save_bench(seat, model, until, strikes, reason)?;
        Ok(earned)
    }

    /// An answer: the strikes were not in a row.
    fn clear_strikes(&self, seat: &str, model: &str) -> Result<(), AppError> {
        self.run(
            "UPDATE benches SET strikes = 0 WHERE seat = ? AND model = ?",
            vec![seat.into(), feed_model_id(seat, model).into()],
        )
    }
}
