//! The approval queue and the audit log.

use sb_contracts::daemon::daemon_types::{ApprovalEntry, ApprovalStatus, AuditEntry};
use sb_js::json::{self, Object, Value};

use super::{
    DaemonStorage, Result, js_text, number, optional_number, optional_text, or_null, text,
};
use crate::host::date_now;

const INSERT_APPROVAL: &str = "INSERT INTO approval_queue (id, tool_name, params, trigger_name, status, created_at, decided_at, decided_by, expires_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)";
const GET_PENDING: &str =
    "SELECT * FROM approval_queue WHERE status = 'pending' ORDER BY created_at ASC";
const GET_BY_ID: &str = "SELECT * FROM approval_queue WHERE id = ?";
const UPDATE_APPROVAL: &str =
    "UPDATE approval_queue SET status = ?, decided_at = ?, decided_by = ? WHERE id = ?";
const GET_EXPIRED: &str =
    "SELECT * FROM approval_queue WHERE status = 'pending' AND expires_at < ?";
const INSERT_AUDIT: &str = "INSERT INTO audit_log (tool_name, params_summary, decision, decided_by, trigger_name, timestamp)
       VALUES (?, ?, ?, ?, ?, ?)";
const RECENT_AUDIT: &str = "SELECT * FROM audit_log ORDER BY timestamp DESC, id DESC LIMIT ?";

/// Prepared by `initialize`.
pub(super) const STATEMENTS: [(&str, &str); 7] = [
    ("insertApproval", INSERT_APPROVAL),
    ("getPending", GET_PENDING),
    ("getApprovalById", GET_BY_ID),
    ("updateApproval", UPDATE_APPROVAL),
    ("getExpired", GET_EXPIRED),
    ("insertAudit", INSERT_AUDIT),
    ("recentAudit", RECENT_AUDIT),
];

/// The parsed params. What this store writes is an object; another JSON value is spread into
/// one, as `{ ...value }` would.
fn params_object(mut parsed: Value) -> Object {
    match &mut parsed {
        Value::Object(object) => std::mem::take(object),
        Value::Array(items) => std::mem::take(items)
            .into_iter()
            .enumerate()
            .map(|(i, item)| (i.to_string(), item))
            .collect(),
        _ => Object::new(),
    }
}

fn row_to_approval_entry(row: &Object) -> Result<ApprovalEntry> {
    let params = js_text(row, "params").unwrap_or_else(|| "null".into());
    Ok(ApprovalEntry {
        id: text(row, "id"),
        tool_name: text(row, "tool_name"),
        params: params_object(json::parse_js(&params)?),
        trigger_name: optional_text(row, "trigger_name"),
        // A status the queue does not write is no longer pending.
        status: ApprovalStatus::parse(&text(row, "status")).unwrap_or(ApprovalStatus::Expired),
        created_at: number(row, "created_at"),
        decided_at: optional_number(row, "decided_at"),
        decided_by: optional_text(row, "decided_by"),
        expires_at: number(row, "expires_at"),
    })
}

fn row_to_audit_entry(row: &Object) -> AuditEntry {
    AuditEntry {
        id: number(row, "id"),
        tool_name: text(row, "tool_name"),
        params_summary: js_text(row, "params_summary"),
        decision: text(row, "decision"),
        decided_by: optional_text(row, "decided_by"),
        trigger_name: optional_text(row, "trigger_name"),
        timestamp: number(row, "timestamp"),
    }
}

impl DaemonStorage {
    pub fn insert_approval(&self, entry: &ApprovalEntry) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("insertApproval", "run")?;
        let params = vec![
            entry.id.as_str().into(),
            entry.tool_name.as_str().into(),
            json::stringify(&Value::Object(entry.params.clone()))?.into(),
            or_null(entry.trigger_name.as_deref()),
            entry.status.as_str().into(),
            entry.created_at.into(),
            or_null(entry.decided_at),
            or_null(entry.decided_by.as_deref()),
            entry.expires_at.into(),
        ];
        self.run_on(&statement, INSERT_APPROVAL, params)?;
        Ok(())
    }

    fn approvals(
        &self,
        name: &str,
        sql: &'static str,
        params: Vec<Value>,
    ) -> Result<Vec<ApprovalEntry>> {
        self.open_connection()?;
        let statement = self.statement(name, "all")?;
        self.all_on(&statement, sql, params)?
            .iter()
            .map(row_to_approval_entry)
            .collect()
    }

    pub fn get_pending(&self) -> Result<Vec<ApprovalEntry>> {
        self.approvals("getPending", GET_PENDING, Vec::new())
    }

    pub fn get_approval_by_id(&self, id: &str) -> Result<Option<ApprovalEntry>> {
        self.open_connection()?;
        let statement = self.statement("getApprovalById", "get")?;
        self.get_on(&statement, GET_BY_ID, vec![id.into()])?
            .as_ref()
            .map(row_to_approval_entry)
            .transpose()
    }

    pub fn update_approval_decision(
        &self,
        id: &str,
        decision: ApprovalStatus,
        decided_by: Option<&str>,
    ) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("updateApproval", "run")?;
        let params = vec![
            decision.as_str().into(),
            date_now().into(),
            or_null(decided_by),
            id.into(),
        ];
        self.run_on(&statement, UPDATE_APPROVAL, params)?;
        Ok(())
    }

    /// Pending approvals past their expiry.
    pub fn get_expired_approvals(&self, now: f64) -> Result<Vec<ApprovalEntry>> {
        self.approvals("getExpired", GET_EXPIRED, vec![now.into()])
    }

    /// Deletes settled approvals created before `older_than`.
    pub fn prune_old_approvals(&self, older_than: f64) -> Result<()> {
        let connection = self.open_connection()?;
        self.run_on(
            &connection,
            "DELETE FROM approval_queue WHERE status != 'pending' AND created_at < ?",
            vec![older_than.into()],
        )?;
        Ok(())
    }

    /// The id of `entry` is not read.
    pub fn insert_audit_entry(&self, entry: &AuditEntry) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("insertAudit", "run")?;
        let params = vec![
            entry.tool_name.as_str().into(),
            or_null(entry.params_summary.clone()),
            entry.decision.as_str().into(),
            or_null(entry.decided_by.as_deref()),
            or_null(entry.trigger_name.as_deref()),
            entry.timestamp.into(),
        ];
        self.run_on(&statement, INSERT_AUDIT, params)?;
        Ok(())
    }

    /// Newest first; `limit` defaults to 50.
    pub fn get_recent_audit(&self, limit: Option<f64>) -> Result<Vec<AuditEntry>> {
        self.open_connection()?;
        let statement = self.statement("recentAudit", "all")?;
        let rows = self.all_on(&statement, RECENT_AUDIT, vec![limit.unwrap_or(50.0).into()])?;
        Ok(rows.iter().map(row_to_audit_entry).collect())
    }
}
