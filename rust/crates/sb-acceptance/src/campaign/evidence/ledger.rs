//! `campaign/evidence-ledger.ts`: the tickets a campaign issued and the receipts it got back. A
//! ticket is written before the producer is dispatched, so a run that never comes back stays
//! visibly incomplete; the receipt is written after, with the receiver's decision.

use sb_js::json::{self, Value};
use sb_js::number::number_to_string;
use sb_js::number::to_number;
use sb_js::{JsString, path, slice16, trim};
use sb_sqlite::{Db, DbError, Handle};

use crate::campaign::producer_evidence::{
    AskedMedium, EvidenceDecision, EvidenceTicket, RequestedSessions, record_sha256,
};

/// A receipt larger than this is not stored whole — its hash and size are.
pub const MAX_STORED_RECEIPT_BYTES: usize = 256 * 1024;

const SCHEMA_SQL: &str = "
      CREATE TABLE IF NOT EXISTS campaign_evidence_runs (
        run_id TEXT PRIMARY KEY,
        campaign_id TEXT NOT NULL,
        generation INTEGER NOT NULL,
        milestone_id TEXT NOT NULL,
        attempt_id TEXT NOT NULL,
        kind TEXT NOT NULL,
        medium TEXT NOT NULL,
        target TEXT,
        revision TEXT NOT NULL,
        dirty INTEGER NOT NULL,
        artifact_sha256 TEXT,
        requested_sessions TEXT,
        issued_at INTEGER NOT NULL,
        state TEXT NOT NULL,
        received_at INTEGER,
        receipt_bytes TEXT,
        receipt_sha256 TEXT,
        receipt_size INTEGER,
        refusal TEXT,
        detail TEXT
      )
    ";

const INDEX_SQL: &str = "CREATE INDEX IF NOT EXISTS idx_evidence_milestone ON campaign_evidence_runs (campaign_id, milestone_id)";

/// One dispatched run.
#[derive(Clone, Debug, PartialEq)]
pub struct LedgerRow {
    pub run_id: String,
    pub campaign_id: String,
    pub generation: f64,
    pub milestone_id: String,
    pub attempt_id: String,
    pub kind: String,
    pub medium: String,
    pub target: Option<String>,
    pub issued_at: f64,
    /// "pending" until a receipt arrives, then "admitted" or "refused"; read back unchecked.
    pub state: String,
    pub received_at: Option<f64>,
    pub refusal: Option<String>,
    pub detail: Option<String>,
    pub record_sha256: Option<String>,
}

/// What `settle` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settled {
    Recorded,
    Unchanged,
    Conflict,
    UnknownRun,
}

impl Settled {
    pub fn as_str(self) -> &'static str {
        match self {
            Settled::Recorded => "recorded",
            Settled::Unchanged => "unchanged",
            Settled::Conflict => "conflict",
            Settled::UnknownRun => "unknown-run",
        }
    }
}

pub struct EvidenceLedger {
    db: Db,
    handle: Handle,
}

fn text(value: &str) -> Value {
    Value::from(value)
}

fn optional(value: Option<&str>) -> Value {
    value.map_or(Value::Null, Value::from)
}

impl EvidenceLedger {
    pub fn new(db: &Db, db_path: &str) -> Result<Self, DbError> {
        sb_sqlite::make_dirs(&path::dirname(db_path))?;
        let handle = db.open(db_path)?;
        db.with(&handle, |connection| {
            sb_sqlite::pragma(connection, "journal_mode = WAL")?;
            sb_sqlite::exec(connection, SCHEMA_SQL)?;
            sb_sqlite::exec(connection, INDEX_SQL)
        })?;
        Ok(Self {
            db: db.clone(),
            handle,
        })
    }

    /// Written before the producer runs: a dispatch nobody settled is visible.
    pub fn issue(&self, ticket: &EvidenceTicket) -> Result<(), DbError> {
        let b = &ticket.binding;
        // A dispatch that accepts more than one producer stores what it asked for, in order.
        let medium = match &b.medium {
            AskedMedium::One(one) => one.as_str().to_owned(),
            AskedMedium::AnyOf(any) => any.iter().map(|m| m.as_str()).collect::<Vec<_>>().join(","),
        };
        let sessions = match &ticket.requested_sessions {
            None => Value::Null,
            Some(RequestedSessions::All) => text("\"all\""),
            Some(RequestedSessions::List(list)) => {
                let list = Value::Array(list.iter().map(|n| Value::Number(*n)).collect());
                // A list of numbers always has a JSON text.
                json::stringify(&list).map_or(Value::Null, Value::from)
            }
        };
        let values = vec![
            text(&b.run_id),
            text(&b.campaign_id),
            Value::Number(b.generation),
            text(&b.milestone_id),
            text(&b.attempt_id),
            text(b.kind.as_str()),
            text(&medium),
            optional(b.target.as_deref()),
            text(&b.revision),
            Value::Number(if b.dirty { 1.0 } else { 0.0 }),
            optional(b.artifact_sha256.as_deref()),
            sessions,
            Value::Number(ticket.issued_at),
        ];
        self.db.with(&self.handle, move |connection| {
            sb_sqlite::run(
                connection,
                "INSERT OR REPLACE INTO campaign_evidence_runs (
          run_id, campaign_id, generation, milestone_id, attempt_id, kind, medium, target,
          revision, dirty, artifact_sha256, requested_sessions, issued_at, state
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending')",
                &values,
            )
            .map(|_| ())
        })
    }

    /// The decision on the bytes that came back: idempotent on identical bytes, a conflict on
    /// different ones.
    pub fn settle(
        &self,
        run_id: &str,
        bytes: Option<&JsString>,
        decision: &EvidenceDecision,
    ) -> Result<Settled, DbError> {
        let id = vec![text(run_id)];
        let row = self.db.with(&self.handle, move |connection| {
            sb_sqlite::get(
                connection,
                "SELECT state, receipt_sha256 FROM campaign_evidence_runs WHERE run_id = ?",
                &id,
            )
        })?;
        let Some(row) = row else {
            return Ok(Settled::UnknownRun);
        };
        let sha = bytes.map(|b| record_sha256(&b.to_string_lossy()));
        if row.get("state") != Some(&text("pending")) {
            let stored = row.get("receipt_sha256").cloned().unwrap_or(Value::Null);
            return Ok(if stored == optional(sha.as_deref()) {
                Settled::Unchanged
            } else {
                Settled::Conflict
            });
        }
        // `bytes.length` counts UTF-16 units.
        let length = bytes.map(JsString::len);
        let (state, refusal, detail) = match decision {
            EvidenceDecision::Admitted { .. } => ("admitted", Value::Null, Value::Null),
            EvidenceDecision::Refused { refusal, detail } => (
                "refused",
                text(refusal.as_str()),
                Value::String(detail.slice(0, Some(500))),
            ),
        };
        let values = vec![
            text(state),
            Value::Number(sb_rt::date_now()),
            bytes
                .filter(|b| b.len() <= MAX_STORED_RECEIPT_BYTES)
                .map_or(Value::Null, |b| Value::String(b.clone())),
            optional(sha.as_deref()),
            #[allow(clippy::cast_precision_loss)] // the length of a string in memory
            length.map_or(Value::Null, |n| Value::Number(n as f64)),
            refusal,
            detail,
            text(run_id),
        ];
        self.db.with(&self.handle, move |connection| {
            sb_sqlite::run(
                connection,
                "UPDATE campaign_evidence_runs
            SET state = ?, received_at = ?, receipt_bytes = ?, receipt_sha256 = ?, receipt_size = ?, refusal = ?, detail = ?
          WHERE run_id = ?",
                &values,
            )
            .map(|_| ())
        })?;
        Ok(Settled::Recorded)
    }

    /// Every run this milestone dispatched, oldest first.
    pub fn for_milestone(
        &self,
        campaign_id: &str,
        milestone_id: &str,
    ) -> Result<Vec<LedgerRow>, DbError> {
        let values = vec![text(campaign_id), text(milestone_id)];
        let rows = self.db.with(&self.handle, move |connection| {
            sb_sqlite::all(
                connection,
                "SELECT run_id, campaign_id, generation, milestone_id, attempt_id, kind, medium, target,
                issued_at, state, received_at, refusal, detail, receipt_sha256
           FROM campaign_evidence_runs
          WHERE campaign_id = ? AND milestone_id = ?
          ORDER BY issued_at ASC",
                &values,
            )
        })?;
        Ok(rows
            .iter()
            .map(|r| {
                let value = |key: &str| r.get(key).cloned().unwrap_or(Value::Undefined);
                let present = |key: &str| {
                    Some(value(key)).filter(|v| !matches!(v, Value::Null | Value::Undefined))
                };
                let string = |key: &str| js_string_of(&value(key));
                LedgerRow {
                    run_id: string("run_id"),
                    campaign_id: string("campaign_id"),
                    generation: js_number_of(&value("generation")),
                    milestone_id: string("milestone_id"),
                    attempt_id: string("attempt_id"),
                    kind: string("kind"),
                    medium: string("medium"),
                    target: present("target").map(|v| js_string_of(&v)),
                    issued_at: js_number_of(&value("issued_at")),
                    state: string("state"),
                    received_at: present("received_at").map(|v| js_number_of(&v)),
                    refusal: present("refusal").map(|v| js_string_of(&v)),
                    detail: present("detail").map(|v| js_string_of(&v)),
                    record_sha256: present("receipt_sha256").map(|v| js_string_of(&v)),
                }
            })
            .collect())
    }

    pub fn close(&self) -> Result<(), DbError> {
        self.db.close(&self.handle)
    }
}

/// The bytes of a blob column, which arrives as a `Buffer` shows itself in JSON.
fn blob(value: &Value) -> Option<String> {
    let data = value.get("data")?.as_array()?;
    let bytes: Vec<u8> = data
        .iter()
        // Each was a byte.
        .filter_map(|b| b.as_number().map(|n| n as u8))
        .collect();
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// `String(column)`.
fn js_string_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.to_string_lossy(),
        Value::Number(n) => number_to_string(*n),
        Value::Null => "null".to_owned(),
        other => blob(other).unwrap_or_else(|| "undefined".to_owned()),
    }
}

/// `Number(column)`.
fn js_number_of(value: &Value) -> f64 {
    match value {
        Value::Number(n) => *n,
        Value::Null => 0.0,
        Value::String(s) => to_number(&s.to_string_lossy()),
        other => blob(other).map_or(f64::NAN, |s| to_number(&s)),
    }
}

/// What the delivery report says about one dispatched run.
pub fn describe_ledger_row(row: &LedgerRow) -> JsString {
    let target = match row.target.as_deref() {
        Some(target) if !target.is_empty() => format!(" [{target}]"),
        _ => String::new(),
    };
    let what = format!("{} receipt{target}", row.kind);
    let run = || JsString::from(row.run_id.as_str()).slice(0, Some(8));
    let joined = |parts: &[&JsString]| {
        let mut units = Vec::new();
        for part in parts {
            units.extend_from_slice(part.units());
        }
        JsString::from_units(units)
    };
    if row.state == "pending" {
        return joined(&[
            &JsString::from(format!("{what}: NOT SETTLED — the run was dispatched (")),
            &run(),
            &JsString::from(") and no receipt came back; its provenance is unverified."),
        ]);
    }
    if row.state == "refused" {
        let line = format!(
            "{what}: REFUSED ({}): {}",
            row.refusal.as_deref().unwrap_or("unknown"),
            row.detail.as_deref().unwrap_or("")
        );
        return JsString::from(trim(&line));
    }
    let record = slice16(row.record_sha256.as_deref().unwrap_or(""), 0, Some(12)).into_owned();
    joined(&[
        &JsString::from(format!("{what}: admitted (run ")),
        &run(),
        &JsString::from(format!(", record {record}).")),
    ])
}
