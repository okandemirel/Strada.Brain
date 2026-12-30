//! `daemon/security/approval-queue.ts`: the approval requests of daemon-initiated tool calls,
//! kept in `daemon.db`; an unanswered one is denied when its time runs out.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::daemon::daemon_events::{
    ApprovalDecidedEvent, ApprovalRequestedEvent, DaemonEvent,
};
use sb_contracts::daemon::daemon_types::{ApprovalEntry, ApprovalStatus, AuditEntry};
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_records::history::project_history_recorder::{
    ProjectHistoryRecorder, ProjectHistoryRecorderInput, ProjectHistoryRecorderOwner,
    safe_record_project_history,
};
use sb_rt::{Emit, date_now};

use crate::daemon::error::DaemonError;

pub use sb_contracts::config::subsystem_config_types::UrgencyLevel;

/// Whether a decision landed. `status` names the entry's status, or `None` for no entry
/// ("missing").
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ApprovalDecisionResult {
    pub applied: bool,
    pub status: Option<ApprovalStatus>,
}

impl ApprovalDecisionResult {
    /// `status` as the original spells it.
    pub fn status_text(&self) -> &'static str {
        self.status.map_or("missing", ApprovalStatus::as_str)
    }
}

pub struct ApprovalQueue {
    storage: Rc<DaemonStorage>,
    timeout_minutes: f64,
    event_bus: Option<Rc<dyn Emit<DaemonEvent>>>,
    /// Where decisions are kept with their owner; absent records nothing.
    project_history: RefCell<Option<ProjectHistoryRecorder>>,
}

pub(crate) fn random_uuid() -> String {
    let mut bytes = [0_u8; 16];
    // Without the system's randomness Node would not have started either.
    if let Err(error) = getrandom::fill(&mut bytes) {
        panic!("no random bytes for a UUID: {error}");
    }
    sb_js::uuid_v4(bytes)
}

/// The JSON of the parameters, cut to 200 units.
fn summarize_params(params: &Object) -> Result<JsString, DaemonError> {
    let json = JsString::from(stringify(&Value::Object(params.clone()))?);
    Ok(if json.len() > 200 {
        let mut cut = json.slice(0, Some(197));
        cut.push_str("...");
        cut
    } else {
        json
    })
}

/// A text that is there and not empty.
fn truthy(text: Option<&str>) -> Option<&str> {
    text.filter(|t| !t.is_empty())
}

impl ApprovalQueue {
    pub fn new(
        storage: Rc<DaemonStorage>,
        timeout_minutes: f64,
        event_bus: Option<Rc<dyn Emit<DaemonEvent>>>,
    ) -> Self {
        ApprovalQueue {
            storage,
            timeout_minutes,
            event_bus,
            project_history: RefCell::new(None),
        }
    }

    pub fn set_project_history_recorder(&self, recorder: Option<ProjectHistoryRecorder>) {
        *self.project_history.borrow_mut() = recorder;
    }

    fn emit(&self, event: DaemonEvent) {
        if let Some(bus) = &self.event_bus {
            bus.emit(&event);
        }
    }

    pub fn enqueue(
        &self,
        tool_name: &str,
        params: &Object,
        trigger_name: Option<&str>,
        urgency: Option<UrgencyLevel>,
    ) -> Result<ApprovalEntry, DaemonError> {
        let now = date_now();
        let entry = ApprovalEntry {
            id: random_uuid(),
            tool_name: tool_name.to_owned(),
            params: params.clone(),
            trigger_name: trigger_name.map(str::to_owned),
            status: ApprovalStatus::Pending,
            created_at: now,
            decided_at: None,
            decided_by: None,
            expires_at: now + self.timeout_minutes * 60.0 * 1000.0,
        };
        self.storage.insert_approval(&entry)?;
        self.emit(DaemonEvent::DaemonApprovalRequested(
            ApprovalRequestedEvent {
                approval_id: entry.id.clone(),
                tool_name: tool_name.to_owned(),
                trigger_name: entry.trigger_name.clone(),
                urgency,
                timestamp: now,
            },
        ));
        Ok(entry)
    }

    pub fn approve(
        &self,
        id: &str,
        decided_by: Option<&str>,
    ) -> Result<ApprovalDecisionResult, DaemonError> {
        self.decide(id, ApprovalStatus::Approved, decided_by)
    }

    pub fn deny(
        &self,
        id: &str,
        decided_by: Option<&str>,
    ) -> Result<ApprovalDecisionResult, DaemonError> {
        self.decide(id, ApprovalStatus::Denied, decided_by)
    }

    /// Denies what has waited too long, and drops what was settled a week ago.
    pub fn expire_stale(&self) -> Result<(), DaemonError> {
        let now = date_now();
        for entry in self.storage.get_expired_approvals(now)? {
            self.expire_entry(&entry, now)?;
        }
        self.storage
            .prune_old_approvals(now - 7.0 * 24.0 * 60.0 * 60.0 * 1000.0)?;
        Ok(())
    }

    fn audit(
        &self,
        entry: &ApprovalEntry,
        decision: ApprovalStatus,
        decided_by: Option<&str>,
        timestamp: impl FnOnce() -> f64,
    ) -> Result<(), DaemonError> {
        let params_summary = Some(summarize_params(&entry.params)?);
        self.storage.insert_audit_entry(&AuditEntry {
            id: 0.0,
            tool_name: entry.tool_name.clone(),
            params_summary,
            decision: decision.as_str().to_owned(),
            decided_by: decided_by.map(str::to_owned),
            trigger_name: entry.trigger_name.clone(),
            timestamp: timestamp(),
        })?;
        Ok(())
    }

    fn record(&self, input: &ProjectHistoryRecorderInput) -> Result<(), DaemonError> {
        let recorder = self.project_history.borrow().clone();
        safe_record_project_history(recorder.as_ref(), input)?;
        Ok(())
    }

    /// A denial by the clock. It is recorded with no owner.
    fn expire_entry(&self, entry: &ApprovalEntry, now: f64) -> Result<(), DaemonError> {
        self.storage
            .update_approval_decision(&entry.id, ApprovalStatus::Expired, None)?;
        self.audit(entry, ApprovalStatus::Expired, None, || now)?;
        let mut payload = Object::new();
        payload.insert("approvalId", entry.id.as_str());
        payload.insert("toolName", entry.tool_name.as_str());
        payload.insert("decision", "expired");
        if let Some(name) = truthy(entry.trigger_name.as_deref()) {
            payload.insert("triggerName", name);
        }
        payload.insert("requestedAt", entry.created_at);
        payload.insert("expiredAt", now);
        self.record(&ProjectHistoryRecorderInput {
            kind: "decision".to_owned(),
            summary: format!("Expired without a decision: {}", entry.tool_name).into(),
            payload: Some(payload),
            ..ProjectHistoryRecorderInput::default()
        })
    }

    pub fn get_pending(&self) -> Result<Vec<ApprovalEntry>, DaemonError> {
        Ok(self.storage.get_pending()?)
    }

    pub fn get_by_id(&self, id: &str) -> Result<Option<ApprovalEntry>, DaemonError> {
        Ok(self.storage.get_approval_by_id(id)?)
    }

    pub fn get_audit_log(&self, limit: Option<f64>) -> Result<Vec<AuditEntry>, DaemonError> {
        Ok(self.storage.get_recent_audit(limit)?)
    }

    fn decide(
        &self,
        id: &str,
        decision: ApprovalStatus,
        decided_by: Option<&str>,
    ) -> Result<ApprovalDecisionResult, DaemonError> {
        let refused = |status| {
            Ok(ApprovalDecisionResult {
                applied: false,
                status,
            })
        };
        let Some(entry) = self.storage.get_approval_by_id(id)? else {
            return refused(None);
        };
        // A decision lands only on a request that is still open,
        if entry.status != ApprovalStatus::Pending {
            return refused(Some(entry.status));
        }
        // and one past its deadline is not, whether or not anything has expired it yet.
        let now = date_now();
        if entry.expires_at <= now {
            self.expire_entry(&entry, now)?;
            return refused(Some(ApprovalStatus::Expired));
        }

        self.storage
            .update_approval_decision(id, decision, decided_by)?;
        self.audit(&entry, decision, decided_by, date_now)?;
        self.emit(DaemonEvent::DaemonApprovalDecided(ApprovalDecidedEvent {
            approval_id: id.to_owned(),
            decision,
            decided_by: decided_by.map(str::to_owned),
            timestamp: date_now(),
        }));

        let decided_by = truthy(decided_by);
        let mut payload = Object::new();
        payload.insert("approvalId", id);
        payload.insert("toolName", entry.tool_name.as_str());
        payload.insert("decision", decision.as_str());
        if let Some(by) = decided_by {
            payload.insert("decidedBy", by);
        }
        if let Some(name) = truthy(entry.trigger_name.as_deref()) {
            payload.insert("triggerName", name);
        }
        payload.insert("paramsSummary", summarize_params(&entry.params)?);
        let verb = if decision == ApprovalStatus::Approved {
            "Approved"
        } else {
            "Denied"
        };
        self.record(&ProjectHistoryRecorderInput {
            kind: "decision".to_owned(),
            summary: format!("{verb} {}", entry.tool_name).into(),
            owner: decided_by.map(|by| ProjectHistoryRecorderOwner {
                user_id: Some(by.into()),
                ..ProjectHistoryRecorderOwner::default()
            }),
            payload: Some(payload),
            ..ProjectHistoryRecorderInput::default()
        })?;
        Ok(ApprovalDecisionResult {
            applied: true,
            status: Some(decision),
        })
    }
}
