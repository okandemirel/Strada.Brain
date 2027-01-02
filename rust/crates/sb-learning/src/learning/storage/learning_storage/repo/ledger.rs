//! The ledgers: lifecycle, credit, exposure, trust signals, response attributions, weekly
//! counters, interventions and verdicts.

use sb_contracts::learning::types::{InstinctStatus, TrustLevel, Verdict};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::secret_patterns::{sanitize_secrets, stringify_redacted};
use sb_rt::date_now;

use super::super::ownership::parse_id_list_or_empty;
use super::super::{LearningStorage, Result, rows};
use crate::learning::storage::json_records as records;

pub(in super::super) const INSERT_VERDICT: &str = "
        INSERT INTO verdicts 
        (id, trajectory_id, judge_type, score, dimensions, feedback, created_at)
        VALUES (?, ?, ?, ?, ?, ?, ?)
      ";

/// A row of the lifecycle log.
#[derive(Clone, Debug, PartialEq)]
pub struct LifecycleEntry {
    pub instinct_id: String,
    pub from_status: InstinctStatus,
    pub to_status: InstinctStatus,
    pub reason: JsString,
    pub confidence_at_transition: f64,
    pub bayesian_alpha: f64,
    pub bayesian_beta: f64,
    pub observation_count: f64,
    pub timestamp: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LifecycleFilter {
    pub instinct_id: Option<String>,
    pub since: Option<f64>,
    pub limit: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreditSource {
    Terminal,
    Observed,
}

impl CreditSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Observed => "observed",
        }
    }
}

/// One run's settled credit for one instinct.
#[derive(Clone, Debug, PartialEq)]
pub struct InstinctCreditRecord {
    pub instinct_id: String,
    pub session_id: String,
    pub task_run_id: Option<String>,
    pub success: bool,
    pub verdict_score: f64,
    pub source: CreditSource,
    pub confidence_before: f64,
    pub confidence_after: f64,
    pub status_at: String,
    /// When the credit settled.
    pub timestamp: f64,
    /// When the run was shown the guidance.
    pub exposed_at: Option<f64>,
    /// False: shown to the run and not applied. An entry that leaves it out is applied.
    pub applied: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CreditFilter {
    pub instinct_id: Option<String>,
    pub task_run_id: Option<String>,
    pub since: Option<f64>,
    pub limit: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExposureEntry {
    pub instinct_id: String,
    pub session_id: String,
    pub task_run_id: Option<String>,
    pub shown_at: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JudgedAs {
    Credited,
    NotApplied,
}

impl JudgedAs {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Credited => "credited",
            Self::NotApplied => "not-applied",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExposureJudgement {
    pub instinct_id: String,
    pub session_id: String,
    pub task_run_id: Option<String>,
    pub judged_as: JudgedAs,
    pub judged_at: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExposureFilter {
    pub since: Option<f64>,
    pub until: Option<f64>,
    pub instinct_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExposureCoverage {
    pub instinct_id: String,
    pub shown: f64,
    pub judged: f64,
    pub first_shown_at: f64,
    pub last_shown_at: f64,
}

/// Credits of runs after a moment, by what is known of their exposure.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CreditSplit {
    pub exposed_after: f64,
    pub settled_after_exposed_before: f64,
    pub exposure_unknown: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustSignal {
    Approval,
    Rejection,
}

impl TrustSignal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approval => "approval",
            Self::Rejection => "rejection",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrustSignalEntry {
    pub instinct_id: String,
    pub user_id: String,
    pub run_key: String,
    pub signal: TrustSignal,
    pub created_at: f64,
    pub keep: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WarnedRule {
    pub instinct_id: String,
    pub tool_name: String,
}

/// One sent message and what a reaction on it is attributed to.
#[derive(Clone, Debug, PartialEq)]
pub struct ResponseAttributionRow {
    pub channel: String,
    pub chat_id: String,
    pub message_ref: String,
    pub run_id: Option<String>,
    pub requester_user_id: Option<String>,
    pub instinct_ids: Vec<String>,
    pub warned_rules: Vec<WarnedRule>,
    pub created_at: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeeklyEvent {
    Promoted,
    Deprecated,
    CoolingStarted,
    CoolingRecovered,
}

impl WeeklyEvent {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Promoted => "promoted",
            Self::Deprecated => "deprecated",
            Self::CoolingStarted => "cooling_started",
            Self::CoolingRecovered => "cooling_recovered",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WeeklyCounter {
    pub week_start: f64,
    pub event_type: String,
    pub count: f64,
}

/// A stored warned-rule list; anything unreadable reads as none.
fn parse_warned_rules(raw: &JsString) -> Vec<WarnedRule> {
    let Ok(parsed) = json::parse_js(raw) else {
        return Vec::new();
    };
    let Some(items) = parsed.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let text = |key| {
                item.get(key)
                    .and_then(Value::as_str)
                    .map(JsString::to_string_lossy)
            };
            Some(WarnedRule {
                instinct_id: text("instinctId")?,
                tool_name: text("toolName")?,
            })
        })
        .collect()
}

fn optional_id(value: &Option<String>) -> Value {
    rows::optional(value.as_deref())
}

/// `entry.taskRunId?.trim() ?? ""`.
fn run_key(task_run_id: &Option<String>) -> Value {
    task_run_id.as_deref().map_or("", sb_js::trim).into()
}

/// A truthy filter: empty text and zero filter nothing.
fn filled(text: &Option<String>) -> Option<&str> {
    text.as_deref().filter(|s| !s.is_empty())
}

fn truthy(n: Option<f64>) -> Option<f64> {
    n.filter(|n| *n != 0.0 && !n.is_nan())
}

const DAY_MS: f64 = 86_400_000.0;

/// Monday 00:00 UTC of the week of `now`.
fn week_start(now: f64) -> f64 {
    let day = (now / DAY_MS).floor();
    // Day 0 was a Thursday.
    let since_monday = (day + 3.0).rem_euclid(7.0);
    (day - since_monday) * DAY_MS
}

/// A credit row with its times as the row holds them, as the ledger prints and compares them.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredCredit {
    pub record: InstinctCreditRecord,
    pub timestamp: Value,
    /// `None` for SQL NULL.
    pub exposed_at: Option<Value>,
}

impl std::ops::Deref for StoredCredit {
    type Target = InstinctCreditRecord;

    fn deref(&self) -> &InstinctCreditRecord {
        &self.record
    }
}

impl LearningStorage {
    /// Records a verdict.
    pub fn record_verdict(&self, verdict: &Verdict) -> Result<()> {
        self.ensure_connection()?;
        self.get_statement("insertVerdict")?;
        let dimensions = rows::optional(stringify_redacted(&records::verdict_dimensions_value(
            &verdict.dimensions,
        ))?);
        let feedback = match verdict.feedback.as_ref().filter(|s| !s.is_empty()) {
            Some(feedback) => Value::String(sanitize_secrets(feedback.clone())?),
            None => Value::Null,
        };
        self.run(
            INSERT_VERDICT,
            vec![
                verdict.id.as_str().into(),
                verdict.trajectory_id.as_str().into(),
                verdict.judge_type.as_str().into(),
                Value::Number(verdict.score),
                dimensions,
                feedback,
                Value::Number(verdict.created_at),
            ],
        )?;
        Ok(())
    }

    pub fn write_lifecycle_log(&self, entry: &LifecycleEntry) -> Result<()> {
        self.ensure_connection()?;
        self.run(
            "
      INSERT INTO instinct_lifecycle_log
      (instinct_id, from_status, to_status, reason, confidence_at_transition, bayesian_alpha, bayesian_beta, observation_count, timestamp)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
    ",
            vec![
                entry.instinct_id.as_str().into(),
                entry.from_status.as_str().into(),
                entry.to_status.as_str().into(),
                Value::String(entry.reason.clone()),
                Value::Number(entry.confidence_at_transition),
                Value::Number(entry.bayesian_alpha),
                Value::Number(entry.bayesian_beta),
                Value::Number(entry.observation_count),
                Value::Number(entry.timestamp),
            ],
        )?;
        Ok(())
    }

    /// The lifecycle log, newest first.
    pub fn get_lifecycle_logs(&self, options: &LifecycleFilter) -> Result<Vec<LifecycleEntry>> {
        let stored = self.get_stored_lifecycle_logs(options)?;
        Ok(stored.into_iter().map(|(entry, _)| entry).collect())
    }

    /// [`LearningStorage::get_lifecycle_logs`] with each row's time as the row holds it.
    pub fn get_stored_lifecycle_logs(
        &self,
        options: &LifecycleFilter,
    ) -> Result<Vec<(LifecycleEntry, Value)>> {
        self.ensure_connection()?;
        let mut sql = "SELECT * FROM instinct_lifecycle_log WHERE 1=1".to_owned();
        let mut params: Vec<Value> = Vec::new();
        if let Some(id) = filled(&options.instinct_id) {
            sql.push_str(" AND instinct_id = ?");
            params.push(id.into());
        }
        if let Some(since) = truthy(options.since) {
            sql.push_str(" AND timestamp >= ?");
            params.push(Value::Number(since));
        }
        sql.push_str(" ORDER BY timestamp DESC");
        if let Some(limit) = truthy(options.limit) {
            sql.push_str(" LIMIT ?");
            params.push(Value::Number(limit));
        }
        Ok(self
            .all(sql, params)?
            .iter()
            .map(|row| {
                (
                    LifecycleEntry {
                        instinct_id: rows::text(row, "instinct_id"),
                        from_status: rows::text(row, "from_status").as_str().into(),
                        to_status: rows::text(row, "to_status").as_str().into(),
                        reason: rows::jstext(row, "reason"),
                        confidence_at_transition: rows::number(row, "confidence_at_transition"),
                        bayesian_alpha: rows::number(row, "bayesian_alpha"),
                        bayesian_beta: rows::number(row, "bayesian_beta"),
                        observation_count: rows::number(row, "observation_count"),
                        timestamp: rows::number(row, "timestamp"),
                    },
                    row.get("timestamp").cloned().unwrap_or_default(),
                )
            })
            .collect())
    }

    pub fn record_instinct_credit(&self, entry: &InstinctCreditRecord) -> Result<()> {
        self.ensure_connection()?;
        self.run(
            "
      INSERT INTO instinct_credit_log
      (instinct_id, session_id, task_run_id, success, verdict_score, source,
       confidence_before, confidence_after, status_at, timestamp, exposed_at, applied)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
    ",
            vec![
                entry.instinct_id.as_str().into(),
                entry.session_id.as_str().into(),
                optional_id(&entry.task_run_id),
                Value::Number(if entry.success { 1.0 } else { 0.0 }),
                Value::Number(entry.verdict_score),
                entry.source.as_str().into(),
                Value::Number(entry.confidence_before),
                Value::Number(entry.confidence_after),
                entry.status_at.as_str().into(),
                Value::Number(entry.timestamp),
                rows::optional(entry.exposed_at),
                Value::Number(if entry.applied { 1.0 } else { 0.0 }),
            ],
        )?;
        Ok(())
    }

    /// "This guidance reached a prompt", once per instinct, session and run; the earliest
    /// time stays.
    pub fn record_instinct_exposure(&self, entry: &ExposureEntry) -> Result<()> {
        self.ensure_connection()?;
        self.run(
            "
      INSERT INTO instinct_exposure_log (instinct_id, session_id, task_run_id, shown_at)
      VALUES (?, ?, ?, ?)
      ON CONFLICT(instinct_id, session_id, task_run_id)
        DO UPDATE SET shown_at = MIN(shown_at, excluded.shown_at)
    ",
            vec![
                entry.instinct_id.as_str().into(),
                entry.session_id.as_str().into(),
                run_key(&entry.task_run_id),
                Value::Number(entry.shown_at),
            ],
        )?;
        Ok(())
    }

    /// Judges an exposure that has no judgement; true when a row moved.
    pub fn mark_instinct_exposure_judged(&self, entry: &ExposureJudgement) -> Result<bool> {
        self.ensure_connection()?;
        let changes = self.run(
            "
      UPDATE instinct_exposure_log SET judged_at = ?, judged_as = ?
      WHERE instinct_id = ? AND session_id = ? AND task_run_id = ? AND judged_at IS NULL
    ",
            vec![
                Value::Number(entry.judged_at.unwrap_or_else(date_now)),
                entry.judged_as.as_str().into(),
                entry.instinct_id.as_str().into(),
                entry.session_id.as_str().into(),
                run_key(&entry.task_run_id),
            ],
        )?;
        Ok(changes > 0)
    }

    /// Exposures and judged exposures per instinct, the most unjudged first.
    pub fn get_exposure_coverage(&self, options: &ExposureFilter) -> Result<Vec<ExposureCoverage>> {
        self.ensure_connection()?;
        let mut sql = "
      SELECT instinct_id,
             COUNT(*) AS shown,
             SUM(CASE WHEN judged_at IS NULL THEN 0 ELSE 1 END) AS judged,
             MIN(shown_at) AS first_shown_at,
             MAX(shown_at) AS last_shown_at
      FROM instinct_exposure_log WHERE 1=1"
            .to_owned();
        let mut params: Vec<Value> = Vec::new();
        if let Some(since) = options.since {
            sql.push_str(" AND shown_at >= ?");
            params.push(Value::Number(since));
        }
        if let Some(until) = options.until {
            sql.push_str(" AND shown_at <= ?");
            params.push(Value::Number(until));
        }
        if let Some(id) = filled(&options.instinct_id) {
            sql.push_str(" AND instinct_id = ?");
            params.push(id.into());
        }
        sql.push_str(" GROUP BY instinct_id ORDER BY (COUNT(*) - SUM(CASE WHEN judged_at IS NULL THEN 0 ELSE 1 END)) DESC");
        Ok(self
            .all(sql, params)?
            .iter()
            .map(|row| ExposureCoverage {
                instinct_id: rows::text(row, "instinct_id"),
                shown: rows::number(row, "shown"),
                judged: rows::number(row, "judged"),
                first_shown_at: rows::number(row, "first_shown_at"),
                last_shown_at: rows::number(row, "last_shown_at"),
            })
            .collect())
    }

    fn prune(&self, sql: &'static str, older_than_ms: f64) -> Result<f64> {
        self.ensure_connection()?;
        Ok(self.run(sql, vec![Value::Number(older_than_ms)])? as f64)
    }

    pub fn prune_instinct_exposures(&self, older_than_ms: f64) -> Result<f64> {
        self.prune(
            "DELETE FROM instinct_exposure_log WHERE shown_at < ?",
            older_than_ms,
        )
    }

    pub fn prune_instinct_credits(&self, older_than_ms: f64) -> Result<f64> {
        self.prune(
            "DELETE FROM instinct_credit_log WHERE timestamp < ?",
            older_than_ms,
        )
    }

    pub fn prune_intervention_log(&self, older_than_ms: f64) -> Result<f64> {
        self.prune(
            "DELETE FROM intervention_log WHERE created_at < ?",
            older_than_ms,
        )
    }

    pub fn prune_trust_signals(&self, older_than_ms: f64) -> Result<f64> {
        self.prune(
            "DELETE FROM instinct_trust_signals WHERE created_at < ?",
            older_than_ms,
        )
    }

    /// Drops dedup markers older than a cutoff.
    pub fn prune_session_hit_markers(&self, older_than_ms: f64) -> Result<f64> {
        self.prune(
            "DELETE FROM instinct_scopes WHERE scope_type = 'session_hit' AND created_at < ?",
            older_than_ms,
        )
    }

    /// The runs an instinct influenced, newest first.
    pub fn get_instinct_credits(
        &self,
        options: &CreditFilter,
    ) -> Result<Vec<InstinctCreditRecord>> {
        let stored = self.get_stored_credits(options)?;
        Ok(stored.into_iter().map(|c| c.record).collect())
    }

    /// [`LearningStorage::get_instinct_credits`] with each row's times as the row holds them.
    pub fn get_stored_credits(&self, options: &CreditFilter) -> Result<Vec<StoredCredit>> {
        self.ensure_connection()?;
        let mut sql = "SELECT * FROM instinct_credit_log WHERE 1=1".to_owned();
        let mut params: Vec<Value> = Vec::new();
        if let Some(id) = filled(&options.instinct_id) {
            sql.push_str(" AND instinct_id = ?");
            params.push(id.into());
        }
        if let Some(run) = filled(&options.task_run_id) {
            sql.push_str(" AND task_run_id = ?");
            params.push(run.into());
        }
        if let Some(since) = options.since {
            sql.push_str(" AND timestamp >= ?");
            params.push(Value::Number(since));
        }
        sql.push_str(" ORDER BY timestamp DESC, id DESC");
        if let Some(limit) = options.limit {
            sql.push_str(" LIMIT ?");
            params.push(Value::Number(limit));
        }
        Ok(self
            .all(sql, params)?
            .iter()
            .map(|row| StoredCredit {
                timestamp: row.get("timestamp").cloned().unwrap_or_default(),
                exposed_at: row
                    .get("exposed_at")
                    .filter(|v| !matches!(v, Value::Null))
                    .cloned(),
                record: InstinctCreditRecord {
                    instinct_id: rows::text(row, "instinct_id"),
                    session_id: rows::text(row, "session_id"),
                    task_run_id: rows::optional_text(row, "task_run_id"),
                    success: rows::number(row, "success") == 1.0,
                    verdict_score: rows::number(row, "verdict_score"),
                    source: if rows::text(row, "source") == "terminal" {
                        CreditSource::Terminal
                    } else {
                        CreditSource::Observed
                    },
                    confidence_before: rows::number(row, "confidence_before"),
                    confidence_after: rows::number(row, "confidence_after"),
                    status_at: rows::text(row, "status_at"),
                    timestamp: rows::number(row, "timestamp"),
                    exposed_at: rows::optional_number(row, "exposed_at"),
                    applied: rows::optional_number(row, "applied").is_none_or(|n| n == 1.0),
                },
            })
            .collect())
    }

    pub fn count_instinct_credits_across(&self, instinct_id: &str, at: f64) -> Result<CreditSplit> {
        self.count_instinct_credits_across_stored(instinct_id, Value::Number(at))
    }

    /// The same, of a time as a row holds it: a text is bound as the text it is.
    pub fn count_instinct_credits_across_stored(
        &self,
        instinct_id: &str,
        at: Value,
    ) -> Result<CreditSplit> {
        self.ensure_connection()?;
        let row = self.get(
            "
      SELECT
        SUM(CASE WHEN exposed_at IS NOT NULL AND exposed_at > ? THEN 1 ELSE 0 END) AS exposed_after,
        SUM(CASE WHEN exposed_at IS NOT NULL AND exposed_at <= ? AND timestamp > ? THEN 1 ELSE 0 END) AS settled_after,
        SUM(CASE WHEN exposed_at IS NULL AND timestamp > ? THEN 1 ELSE 0 END) AS unknown_exposure
      FROM instinct_credit_log WHERE instinct_id = ?
    ",
            vec![at.clone(), at.clone(), at.clone(), at, instinct_id.into()],
        )?;
        let row = row.unwrap_or_default();
        Ok(CreditSplit {
            exposed_after: rows::number(&row, "exposed_after"),
            settled_after_exposed_before: rows::number(&row, "settled_after"),
            exposure_unknown: rows::number(&row, "unknown_exposure"),
        })
    }

    /// One person's signal for one run counts once; only the newest `keep` rows of an
    /// instinct stay.
    pub fn record_trust_signal(&self, entry: &TrustSignalEntry) -> Result<bool> {
        self.ensure_connection()?;
        let changes = self.run(
            "
      INSERT OR IGNORE INTO instinct_trust_signals (instinct_id, user_id, run_key, signal, created_at)
      VALUES (?, ?, ?, ?, ?)
    ",
            vec![
                entry.instinct_id.as_str().into(),
                entry.user_id.as_str().into(),
                entry.run_key.as_str().into(),
                entry.signal.as_str().into(),
                Value::Number(entry.created_at),
            ],
        )?;
        if changes == 0 {
            return Ok(false);
        }
        self.run(
            "
      DELETE FROM instinct_trust_signals WHERE instinct_id = ? AND id NOT IN (
        SELECT id FROM instinct_trust_signals WHERE instinct_id = ? ORDER BY id DESC LIMIT ?
      )
    ",
            vec![
                entry.instinct_id.as_str().into(),
                entry.instinct_id.as_str().into(),
                Value::Number(entry.keep),
            ],
        )?;
        Ok(true)
    }

    pub fn get_trust_signals(&self, instinct_id: &str, limit: f64) -> Result<Vec<TrustSignal>> {
        self.ensure_connection()?;
        Ok(self
            .all(
                "SELECT signal FROM instinct_trust_signals WHERE instinct_id = ? ORDER BY id DESC LIMIT ?",
                vec![instinct_id.into(), Value::Number(limit)],
            )?
            .iter()
            .map(|row| {
                if rows::text(row, "signal") == "approval" {
                    TrustSignal::Approval
                } else {
                    TrustSignal::Rejection
                }
            })
            .collect())
    }

    /// Writes only the trust level.
    pub fn update_instinct_trust_level(
        &self,
        instinct_id: &str,
        trust_level: &TrustLevel,
    ) -> Result<()> {
        self.ensure_connection()?;
        self.run(
            "UPDATE instincts SET trust_level = ? WHERE id = ?",
            vec![trust_level.as_str().into(), instinct_id.into()],
        )?;
        Ok(())
    }

    /// Remembers what a sent message is attributed to, replacing what was there.
    pub fn record_response_attribution(&self, entry: &ResponseAttributionRow) -> Result<()> {
        self.ensure_connection()?;
        let warned = entry
            .warned_rules
            .iter()
            .map(|rule| {
                let mut o = Object::new();
                o.insert("instinctId", Value::from(rule.instinct_id.as_str()));
                o.insert("toolName", Value::from(rule.tool_name.as_str()));
                Value::Object(o)
            })
            .collect::<Vec<_>>();
        let instinct_ids = json::stringify(&records::string_array(&entry.instinct_ids))?;
        let warned = json::stringify(&Value::Array(warned))?;
        self.run(
            "
      INSERT OR REPLACE INTO response_attributions
        (channel, chat_id, message_ref, run_id, requester_user_id, instinct_ids, warned_rules, created_at)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?)
    ",
            vec![
                entry.channel.as_str().into(),
                entry.chat_id.as_str().into(),
                entry.message_ref.as_str().into(),
                optional_id(&entry.run_id),
                optional_id(&entry.requester_user_id),
                instinct_ids.into(),
                warned.into(),
                Value::Number(entry.created_at),
            ],
        )?;
        Ok(())
    }

    /// The attribution of a message, or of the chat's newest response.
    pub fn get_response_attribution(
        &self,
        channel: &str,
        chat_id: &str,
        message_ref: Option<&str>,
        since: f64,
    ) -> Result<Option<ResponseAttributionRow>> {
        self.ensure_connection()?;
        let row = match message_ref {
            None => self.get(
                "
          SELECT * FROM response_attributions WHERE channel = ? AND chat_id = ? AND created_at >= ?
          ORDER BY id DESC LIMIT 1
        ",
                vec![channel.into(), chat_id.into(), Value::Number(since)],
            )?,
            Some(message_ref) => self.get(
                "
          SELECT * FROM response_attributions
          WHERE channel = ? AND chat_id = ? AND message_ref = ? AND created_at >= ?
        ",
                vec![
                    channel.into(),
                    chat_id.into(),
                    message_ref.into(),
                    Value::Number(since),
                ],
            )?,
        };
        Ok(row.map(|row| ResponseAttributionRow {
            channel: rows::text(&row, "channel"),
            chat_id: rows::text(&row, "chat_id"),
            message_ref: rows::text(&row, "message_ref"),
            run_id: rows::optional_text(&row, "run_id"),
            requester_user_id: rows::optional_text(&row, "requester_user_id"),
            instinct_ids: parse_id_list_or_empty(row.get("instinct_ids")),
            warned_rules: parse_warned_rules(&rows::jstext(&row, "warned_rules")),
            created_at: rows::number(&row, "created_at"),
        }))
    }

    /// Drops old attributions, then all but the newest `keep`.
    pub fn prune_response_attributions(&self, older_than_ms: f64, keep: f64) -> Result<f64> {
        let aged = self.prune(
            "DELETE FROM response_attributions WHERE created_at < ?",
            older_than_ms,
        )?;
        let excess = self.run(
            "
      DELETE FROM response_attributions WHERE id NOT IN (
        SELECT id FROM response_attributions ORDER BY id DESC LIMIT ?
      )
    ",
            vec![Value::Number(keep)],
        )?;
        Ok(aged + excess as f64)
    }

    pub fn increment_weekly_counter(&self, event: WeeklyEvent) -> Result<()> {
        self.ensure_connection()?;
        self.run(
            "
      INSERT INTO instinct_weekly_counters (week_start, event_type, count)
      VALUES (?, ?, 1)
      ON CONFLICT(week_start, event_type) DO UPDATE SET count = count + 1
    ",
            vec![Value::Number(week_start(date_now())), event.as_str().into()],
        )?;
        Ok(())
    }

    /// The counters of the last weeks (4 when not said).
    pub fn get_weekly_counters(&self, weeks_since: Option<f64>) -> Result<Vec<WeeklyCounter>> {
        self.ensure_connection()?;
        let since = date_now() - (weeks_since.unwrap_or(4.0) * 7.0 * 24.0 * 60.0 * 60.0 * 1000.0);
        Ok(self
            .all(
                "
      SELECT * FROM instinct_weekly_counters
      WHERE week_start >= ?
      ORDER BY week_start DESC, event_type ASC
    ",
                vec![Value::Number(since)],
            )?
            .iter()
            .map(|row| WeeklyCounter {
                week_start: rows::number(row, "week_start"),
                event_type: rows::text(row, "event_type"),
                count: rows::number(row, "count"),
            })
            .collect())
    }
}
