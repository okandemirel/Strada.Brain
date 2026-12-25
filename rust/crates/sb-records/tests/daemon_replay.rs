//! Sessions recorded from `src/daemon/daemon-storage.ts`
//! (`rust/fixtures/sb-records/W4-REC1/record-daemon.ts`): the same calls on the same database
//! give the same answers, errors, rows, bytes and schema.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
mod rec1_common;

use common::{TempDir, dump};
use rec1_common::*;
use sb_contracts::config::subsystem_config_types::UrgencyLevel;
use sb_contracts::daemon::daemon_types::{ApprovalEntry, ApprovalStatus, AuditEntry, CircuitState};
use sb_contracts::daemon::reporting::notification_types::TriggerFireResult;
use sb_js::json::{Object, Value};
use sb_records::daemon::daemon_storage::*;
use sb_records::host::test_hooks::set_now;
use sb_replay::{Outcome, assert_replay};

struct World {
    dir: TempDir,
    file: String,
    db: sb_sqlite::Db,
}

impl World {
    fn store(&self) -> DaemonStorage {
        DaemonStorage::new(self.db.clone(), self.file.clone())
            .with_strada_home(self.dir.join("home"))
    }
}

fn text(value: &str) -> Value {
    value.into()
}

fn maybe<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Undefined, Into::into)
}

fn nullable<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

fn approval(e: &ApprovalEntry) -> Value {
    object(vec![
        ("id", text(&e.id)),
        ("toolName", text(&e.tool_name)),
        ("params", Value::Object(e.params.clone())),
        ("triggerName", maybe(e.trigger_name.clone())),
        ("status", text(e.status.as_str())),
        ("createdAt", e.created_at.into()),
        ("decidedAt", maybe(e.decided_at)),
        ("decidedBy", maybe(e.decided_by.clone())),
        ("expiresAt", e.expires_at.into()),
    ])
}

fn history_row(r: &ProjectHistoryRow) -> Value {
    object(vec![
        ("id", text(&r.id)),
        ("kind", text(&r.kind)),
        ("project_id", text(&r.project_id)),
        ("owner_scope", nullable(r.owner_scope.clone())),
        ("owner_user_id", nullable(r.owner_user_id.clone())),
        ("owner_profile_id", nullable(r.owner_profile_id.clone())),
        ("shared_with", nullable(r.shared_with.clone())),
        ("campaign_revision", nullable(r.campaign_revision.clone())),
        ("commit_sha", nullable(r.commit_sha.clone())),
        ("summary", text(&r.summary)),
        ("payload", text(&r.payload)),
        ("recorded_at", r.recorded_at.into()),
    ])
}

/// The columns of a row in the order the table has them: a migrated table differs.
fn same_columns(expected: &Value, actual: Value) -> Value {
    match (expected, &actual) {
        (Value::Object(e), Value::Object(a)) => Value::Object(
            e.keys()
                .filter_map(|k| {
                    Some((
                        k.clone(),
                        same_columns(e.get(k.clone())?, a.get(k.clone())?.clone()),
                    ))
                })
                .collect(),
        ),
        (Value::Array(e), Value::Array(a)) if e.len() == a.len() => Value::Array(
            e.iter()
                .zip(a)
                .map(|(e, a)| same_columns(e, a.clone()))
                .collect(),
        ),
        _ => actual,
    }
}

fn params_of(value: &Value) -> Object {
    fields(value).clone()
}

fn sourced(e: &Object) -> SourcedBudgetEntry {
    SourcedBudgetEntry {
        cost_usd: num(e.get("costUsd").unwrap()),
        model: opt_str(e.get("model")),
        tokens_in: opt_num(e.get("tokensIn")),
        tokens_out: opt_num(e.get("tokensOut")),
        trigger_name: opt_str(e.get("triggerName")),
        timestamp: num(e.get("timestamp").unwrap()),
        source: opt_str(e.get("source")).unwrap_or_default(),
        agent_id: opt_str(e.get("agentId")),
        task_id: opt_str(e.get("taskId")),
        campaign_id: opt_str(e.get("campaignId")),
    }
}

fn urgency(value: &Value) -> UrgencyLevel {
    UrgencyLevel::parse(&str_of(value)).unwrap()
}

fn call(w: &World, store: &mut DaemonStorage, step: &[Value]) -> Result<Value, DaemonStorageError> {
    let op = str_of(&step[0]);
    let a = &step[1..];
    let s = |i| str_of(arg(a, i));
    let os = |i: usize| opt_str(Some(arg(a, i)));
    let n = |i| num(arg(a, i));
    let done = |()| Value::Undefined;
    let total = |t: BudgetTotal| {
        object(vec![
            ("totalUsd", t.total_usd.into()),
            ("entries", t.entries.into()),
        ])
    };
    Ok(match op.as_str() {
        "new" => {
            *store = w.store();
            Value::Undefined
        }
        "now" => {
            set_now(Some(n(0)));
            Value::Undefined
        }
        "sql" => {
            let connection = sb_sqlite::open_database(&w.file)?;
            sb_sqlite::exec(&connection, &s(0))?;
            Value::Undefined
        }
        "dump" => dump(&w.file),
        "initialize" => done(store.initialize()?),
        "close" => done(store.close()?),
        "getDatabase" => {
            store.get_database()?;
            Value::Undefined
        }
        "transaction" => {
            let steps = a[0].as_array().unwrap().to_vec();
            let fail = os(1);
            let shared: &DaemonStorage = store;
            // `close` is the one call a recorded transaction makes on the store itself.
            shared.budget_transaction(|| {
                let out: Vec<Value> = steps
                    .iter()
                    .map(|step| inner(w, shared, step.as_array().unwrap()))
                    .collect();
                match fail {
                    Some(message) => {
                        Err(DaemonStorageError::Db(sb_sqlite::DbError::Error(message)))
                    }
                    None => Ok(Value::Array(out)),
                }
            })?
        }
        _ => return on_store(store, &op, a, &s, &os, &n, &total),
    })
}

fn inner(w: &World, store: &DaemonStorage, step: &[Value]) -> Value {
    let op = str_of(&step[0]);
    let a = &step[1..];
    let s = |i| str_of(arg(a, i));
    let os = |i: usize| opt_str(Some(arg(a, i)));
    let n = |i| num(arg(a, i));
    let total = |t: BudgetTotal| {
        object(vec![
            ("totalUsd", t.total_usd.into()),
            ("entries", t.entries.into()),
        ])
    };
    let result = if op == "transaction" {
        let steps = a[0].as_array().unwrap().to_vec();
        let fail = os(1);
        store.budget_transaction(|| {
            let out: Vec<Value> = steps
                .iter()
                .map(|step| inner(w, store, step.as_array().unwrap()))
                .collect();
            match fail {
                Some(message) => Err(DaemonStorageError::Db(sb_sqlite::DbError::Error(message))),
                None => Ok(Value::Array(out)),
            }
        })
    } else if op == "close" {
        store.close().map(|()| Value::Undefined)
    } else {
        on_store(store, &op, a, &s, &os, &n, &total)
    };
    match result {
        Ok(value) => gave(value),
        Err(e) => thrown(e.name(), &e.to_string(), w.dir.path()),
    }
}

#[allow(clippy::too_many_arguments)]
fn on_store(
    store: &DaemonStorage,
    op: &str,
    a: &[Value],
    s: &dyn Fn(usize) -> String,
    os: &dyn Fn(usize) -> Option<String>,
    n: &dyn Fn(usize) -> f64,
    total: &dyn Fn(BudgetTotal) -> Value,
) -> Result<Value, DaemonStorageError> {
    let done = |()| Value::Undefined;
    let first = || fields(arg(a, 0));
    let get = |key: &str| first().get(key);
    Ok(match op {
        "insertBudgetEntry" => done(store.insert_budget_entry(&BudgetEntryInsert {
            cost_usd: num(get("costUsd").unwrap()),
            model: opt_str(get("model")),
            tokens_in: opt_num(get("tokensIn")),
            tokens_out: opt_num(get("tokensOut")),
            trigger_name: opt_str(get("triggerName")),
            timestamp: num(get("timestamp").unwrap()),
        })?),
        "sumBudgetSince" => store.sum_budget_since(n(0))?.into(),
        "migrateAgentBudget" => done(store.migrate_agent_budget()?),
        "migrateBudgetSource" => done(store.migrate_budget_source()?),
        "sumBudgetForTask" => total(store.sum_budget_for_task(&s(0))?),
        "sumBudgetForCampaign" => total(store.sum_budget_for_campaign(&s(0))?),
        "sumBudgetSinceForAgent" => store.sum_budget_since_for_agent(n(0), &s(1))?.into(),
        "sumBudgetGroupByAgent" => list(
            store
                .sum_budget_group_by_agent(n(0))?
                .into_iter()
                .map(|(agent, sum)| list([agent.into(), sum.into()])),
        ),
        "sumBudgetBySource" => Value::Object(store.sum_budget_by_source(n(0))?),
        "sumBudgetForSource" => store.sum_budget_for_source(&s(0), n(1))?.into(),
        "getDailyHistory" => list(store.get_daily_history(n(0))?.into_iter().map(|d| {
            object(vec![
                ("day", nullable(d.day)),
                ("source", nullable(d.source)),
                ("total", d.total.into()),
            ])
        })),
        "insertBudgetEntryWithSource" => {
            done(store.insert_budget_entry_with_source(&sourced(first()))?)
        }
        "upsertBudgetReservation" => {
            done(store.upsert_budget_reservation(&BudgetReservationUpsert {
                id: opt_str(get("id")).unwrap(),
                source: opt_str(get("source")).unwrap(),
                source_id: opt_str(get("sourceId")),
                estimate_usd: num(get("estimateUsd").unwrap()),
                charged_usd: num(get("chargedUsd").unwrap()),
                owner_pid: num(get("ownerPid").unwrap()),
                owner_generation: opt_str(get("ownerGeneration")),
                owner_host: opt_str(get("ownerHost")),
                created_at: num(get("createdAt").unwrap()),
                last_activity_at: opt_num(get("lastActivityAt")),
            })?)
        }
        "chargeBudgetReservation" => done(store.charge_budget_reservation(&s(0), n(1), n(2))?),
        "deleteBudgetReservation" => done(store.delete_budget_reservation(&s(0))?),
        "reconcileBudgetReservation" => store.reconcile_budget_reservation(&s(0), n(1))?.into(),
        "listBudgetReservations" => list(store.list_budget_reservations()?.into_iter().map(|r| {
            object(vec![
                ("id", text(&r.id)),
                ("source", text(&r.source)),
                ("sourceId", nullable(r.source_id)),
                ("estimateUsd", r.estimate_usd.into()),
                ("chargedUsd", r.charged_usd.into()),
                ("ownerHost", nullable(r.owner_host)),
                ("claimSeq", nullable(r.claim_seq)),
                ("ownerPid", r.owner_pid.into()),
                ("ownerGeneration", nullable(r.owner_generation)),
                ("createdAt", r.created_at.into()),
                ("lastActivityAt", nullable(r.last_activity_at)),
                ("reconciledAt", nullable(r.reconciled_at)),
            ])
        })),
        "touchBudgetOwner" => {
            done(store.touch_budget_owner(n(0), &s(1), n(2), os(3).as_deref())?)
        }
        "listBudgetOwners" => list(store.list_budget_owners()?.into_iter().map(|o| {
            object(vec![
                ("ownerPid", o.owner_pid.into()),
                ("ownerGeneration", text(&o.owner_generation)),
                ("heartbeatAt", o.heartbeat_at.into()),
                ("registeredAt", maybe(o.registered_at)),
                ("registeredSeq", maybe(o.registered_seq)),
                ("ownerHost", maybe(o.owner_host)),
            ])
        })),
        "pruneBudgetOwners" => done(store.prune_budget_owners(n(0))?),
        "nextBudgetClaimSeq" => store.next_budget_claim_seq()?.into(),
        "getBudgetConfig" => maybe(store.get_budget_config(&s(0))?),
        "setBudgetConfig" => done(store.set_budget_config(&s(0), &s(1))?),
        "getAllBudgetConfig" => Value::Object(store.get_all_budget_config()?),
        "getSettingsOverride" => maybe(store.get_settings_override(&s(0), os(1).as_deref())?),
        "setSettingsOverride" => {
            done(store.set_settings_override(&s(0), &s(1), os(2).as_deref())?)
        }
        "insertApproval" => done(store.insert_approval(&ApprovalEntry {
            id: opt_str(get("id")).unwrap(),
            tool_name: opt_str(get("toolName")).unwrap(),
            params: params_of(get("params").unwrap()),
            trigger_name: opt_str(get("triggerName")),
            status: ApprovalStatus::parse(&opt_str(get("status")).unwrap()).unwrap(),
            created_at: num(get("createdAt").unwrap()),
            decided_at: opt_num(get("decidedAt")),
            decided_by: opt_str(get("decidedBy")),
            expires_at: num(get("expiresAt").unwrap()),
        })?),
        "getPending" => list(store.get_pending()?.iter().map(approval)),
        "getApprovalById" => store
            .get_approval_by_id(&s(0))?
            .map_or(Value::Undefined, |e| approval(&e)),
        "updateApprovalDecision" => done(store.update_approval_decision(
            &s(0),
            ApprovalStatus::parse(&s(1)).unwrap(),
            os(2).as_deref(),
        )?),
        "getExpiredApprovals" => list(store.get_expired_approvals(n(0))?.iter().map(approval)),
        "pruneOldApprovals" => done(store.prune_old_approvals(n(0))?),
        "insertAuditEntry" => done(store.insert_audit_entry(&AuditEntry {
            id: 0.0,
            tool_name: opt_str(get("toolName")).unwrap(),
            params_summary: get("paramsSummary").and_then(Value::as_str).cloned(),
            decision: opt_str(get("decision")).unwrap(),
            decided_by: opt_str(get("decidedBy")),
            trigger_name: opt_str(get("triggerName")),
            timestamp: num(get("timestamp").unwrap()),
        })?),
        "getRecentAudit" => list(
            store
                .get_recent_audit(arg(a, 0).as_number())?
                .into_iter()
                .map(|e| {
                    object(vec![
                        ("id", e.id.into()),
                        ("toolName", text(&e.tool_name)),
                        ("paramsSummary", maybe(e.params_summary)),
                        ("decision", text(&e.decision)),
                        ("decidedBy", maybe(e.decided_by)),
                        ("triggerName", maybe(e.trigger_name)),
                        ("timestamp", e.timestamp.into()),
                    ])
                }),
        ),
        "upsertCircuitState" => done(store.upsert_circuit_state(
            &s(0),
            CircuitState::parse(&s(1)).unwrap(),
            n(2),
            arg(a, 3).as_number(),
            n(4),
        )?),
        "getAllCircuitStates" => list(store.get_all_circuit_states()?.into_iter().map(|(k, c)| {
            list([
                k.into(),
                object(vec![
                    ("state", text(c.state.as_str())),
                    ("consecutiveFailures", c.consecutive_failures.into()),
                    ("lastFailureTime", nullable(c.last_failure_time)),
                    ("cooldownMs", c.cooldown_ms.into()),
                ]),
            ])
        })),
        "setDaemonState" => done(store.set_daemon_state(&s(0), &s(1))?),
        "getDaemonState" => maybe(store.get_daemon_state(&s(0))?),
        "insertNotificationBuffer" => done(store.insert_notification_buffer(&BufferInsert {
            urgency: urgency(get("urgency").unwrap()),
            title: get("title").and_then(Value::as_str).cloned().unwrap(),
            message: get("message").and_then(Value::as_str).cloned().unwrap(),
            action_hint: get("actionHint").and_then(Value::as_str).cloned(),
            source_event: opt_str(get("sourceEvent")),
            created_at: num(get("createdAt").unwrap()),
            chat_id: opt_str(get("chatId")),
            channel_type: opt_str(get("channelType")),
        })?),
        "getBufferedNotifications" => {
            list(store.get_buffered_notifications()?.into_iter().map(|b| {
                object(vec![
                    ("id", b.id.into()),
                    ("urgency", text(b.urgency.as_str())),
                    ("title", b.title.into()),
                    ("message", b.message.into()),
                    ("actionHint", maybe(b.action_hint)),
                    ("sourceEvent", maybe(b.source_event)),
                    ("createdAt", b.created_at.into()),
                    ("chatId", maybe(b.chat_id)),
                    ("channelType", maybe(b.channel_type)),
                ])
            }))
        }
        "clearNotificationBuffer" => done(store.clear_notification_buffer()?),
        "pruneNotificationBuffer" => {
            let levels: Vec<UrgencyLevel> =
                arg(a, 1).as_array().unwrap().iter().map(urgency).collect();
            done(store.prune_notification_buffer(n(0), &levels)?)
        }
        "insertNotificationHistory" => done(
            store.insert_notification_history(&NotificationInsert {
                urgency: urgency(get("urgency").unwrap()),
                title: get("title").and_then(Value::as_str).cloned().unwrap(),
                message: get("message").and_then(Value::as_str).cloned().unwrap(),
                delivered_to: get("deliveredTo")
                    .and_then(Value::as_array)
                    .unwrap()
                    .iter()
                    .map(str_of)
                    .collect(),
                created_at: num(get("createdAt").unwrap()),
            })?,
        ),
        "getNotificationHistory" => list(
            store
                .get_notification_history(n(0), os(1).map(|l| UrgencyLevel::parse(&l).unwrap()))?
                .into_iter()
                .map(|h| {
                    object(vec![
                        ("id", h.id.into()),
                        ("urgency", text(h.urgency.as_str())),
                        ("title", h.title.into()),
                        ("message", h.message.into()),
                        (
                            "deliveredTo",
                            list(h.delivered_to.into_iter().map(Value::from)),
                        ),
                        ("createdAt", h.created_at.into()),
                    ])
                }),
        ),
        "insertTriggerFireHistory" => {
            done(store.insert_trigger_fire_history(&TriggerFireInsert {
                trigger_name: opt_str(get("triggerName")).unwrap(),
                result: TriggerFireResult::parse(&opt_str(get("result")).unwrap()).unwrap(),
                duration_ms: opt_num(get("durationMs")),
                task_id: opt_str(get("taskId")),
                timestamp: num(get("timestamp").unwrap()),
            })?)
        }
        "getTriggerFireHistory" => list(
            store
                .get_trigger_fire_history(&s(0), n(1))?
                .into_iter()
                .map(|f| {
                    object(vec![
                        ("id", f.id.into()),
                        ("triggerName", text(&f.trigger_name)),
                        ("result", text(f.result.as_str())),
                        ("durationMs", maybe(f.duration_ms)),
                        ("taskId", maybe(f.task_id)),
                        ("timestamp", f.timestamp.into()),
                    ])
                }),
        ),
        "pruneTriggerFireHistoryByAge" => store.prune_trigger_fire_history_by_age(n(0))?.into(),
        "pruneLedgers" => {
            let pruned = store.prune_ledgers(LedgerRetention {
                notification_retention_ms: num(get("notificationRetentionMs").unwrap()),
                deployment_retention_ms: num(get("deploymentRetentionMs").unwrap()),
                budget_retention_ms: num(get("budgetRetentionMs").unwrap()),
                now: opt_num(get("now")),
            })?;
            object(vec![
                ("notifications", pruned.notifications.into()),
                ("deployments", pruned.deployments.into()),
                ("budgetEntries", pruned.budget_entries.into()),
            ])
        }
        "insertProjectHistoryRow" => {
            done(store.insert_project_history_row(&ProjectHistoryRow {
                id: opt_str(get("id")).unwrap(),
                kind: opt_str(get("kind")).unwrap(),
                project_id: opt_str(get("project_id")).unwrap(),
                owner_scope: opt_str(get("owner_scope")),
                owner_user_id: opt_str(get("owner_user_id")),
                owner_profile_id: opt_str(get("owner_profile_id")),
                shared_with: opt_str(get("shared_with")),
                campaign_revision: opt_str(get("campaign_revision")),
                commit_sha: opt_str(get("commit_sha")),
                summary: opt_str(get("summary")).unwrap(),
                payload: opt_str(get("payload")).unwrap(),
                recorded_at: num(get("recorded_at").unwrap()),
            })?)
        }
        "getProjectHistoryHighWaterMark" => store.get_project_history_high_water_mark()?.into(),
        "getProjectHistoryRow" => store
            .get_project_history_row(&s(0), os(1).as_deref())?
            .map_or(Value::Undefined, |r| history_row(&r)),
        "listProjectHistoryRows" => {
            let empty = Object::new();
            let q = arg(a, 0).as_object().unwrap_or(&empty);
            let rows = store.list_project_history_rows(&ProjectHistoryQuery {
                viewer: opt_str(q.get("viewer")),
                project_id: opt_str(q.get("projectId")),
                kinds: q
                    .get("kinds")
                    .and_then(Value::as_array)
                    .map(|k| k.iter().map(str_of).collect()),
                limit: opt_num(q.get("limit")),
            })?;
            list(rows.iter().map(history_row))
        }
        other => panic!("unknown call {other}"),
    })
}

#[test]
fn daemon_storage_sessions() {
    let report = assert_replay(&fixtures().join("daemon.json"), |case| {
        let (steps, from) = session(case);
        let dir = TempDir::new();
        let file = dir.join("db/store.db");
        if let Some(from) = from {
            std::fs::create_dir_all(dir.join("db")).unwrap();
            std::fs::copy(committed(&from), &file).unwrap();
        }
        let w = World {
            dir,
            file,
            db: db(),
        };
        set_now(Some(START));
        let mut store = w.store();
        let mut out = Vec::new();
        let expected = match &case.expect {
            Outcome::Ok(Value::Array(steps)) => Some(steps),
            _ => None,
        };
        for (i, step) in steps.iter().enumerate() {
            let outcome = match call(&w, &mut store, step) {
                Ok(value) => gave(value),
                Err(e) => thrown(e.name(), &e.to_string(), w.dir.path()),
            };
            let outcome = encode(&outcome);
            out.push(match expected.and_then(|e| e.get(i)) {
                // A row read with `SELECT *` has the columns in the order of its table.
                Some(expected) if str_of(&step[0]).contains("ProjectHistoryRow") => {
                    same_columns(expected, outcome)
                }
                _ => outcome,
            });
        }
        Outcome::ok(Value::Array(out))
    });
    assert!(report.total > 0);
}
