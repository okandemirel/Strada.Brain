//! Sessions recorded from `src/identity/identity-state.ts`
//! (`rust/fixtures/sb-records/W4-REC1/record-identity.ts`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
mod rec1_common;

use common::{TempDir, dump};
use rec1_common::*;
use sb_js::json::Value;
use sb_records::host::test_hooks::{set_now, set_random_byte};
use sb_records::identity::identity_state::{IdentityState, IdentityStateManager};
use sb_replay::{Outcome, assert_replay};
use sb_sqlite::DbError;

fn state(s: IdentityState) -> Value {
    object(vec![
        ("agentUuid", s.agent_uuid.into()),
        ("agentName", s.agent_name.into()),
        ("firstBootTs", s.first_boot_ts.into()),
        ("bootCount", s.boot_count.into()),
        ("cumulativeUptimeMs", s.cumulative_uptime_ms.into()),
        ("lastActivityTs", s.last_activity_ts.into()),
        ("totalMessages", s.total_messages.into()),
        ("totalTasks", s.total_tasks.into()),
        ("projectContext", s.project_context.into()),
        ("cleanShutdown", s.clean_shutdown.into()),
        (
            "previousSessionActivityTs",
            s.previous_session_activity_ts
                .map_or(Value::Undefined, Value::from),
        ),
    ])
}

/// The state as `JSON.stringify` leaves it: a number that is none is `null`.
fn as_json(value: Value) -> Value {
    let text = sb_js::json::stringify(&value).unwrap();
    sb_js::json::parse(&text).unwrap()
}

#[test]
fn identity_state_sessions() {
    set_random_byte(Some(BYTE));
    let report = assert_replay(&fixtures().join("identity.json"), |case| {
        let (steps, _) = session(case);
        let input = decode(&case.input);
        set_now(Some(START));
        let dir = TempDir::new();
        // The recording's world holds this folder, so a path may name it.
        std::fs::create_dir(dir.join("home")).unwrap();
        let file = dir.join(&opt_str(input.get("path")).unwrap());
        let db = db();
        let make = |name: Option<String>| {
            IdentityStateManager::new(db.clone(), file.clone(), name)
                .with_strada_home(dir.join("home"))
        };
        let mut manager = make(None);
        let mut out = Vec::new();
        for step in &steps {
            let op = str_of(&step[0]);
            let a = &step[1..];
            let done = |()| Value::Undefined;
            let result: Result<Value, DbError> = (|| {
                Ok(match op.as_str() {
                    "new" => {
                        manager = make(opt_str(Some(arg(a, 0))));
                        Value::Undefined
                    }
                    "now" => {
                        set_now(Some(num(&a[0])));
                        Value::Undefined
                    }
                    "sql" => {
                        let connection = sb_sqlite::open_database(&sb_js::path::normalize(&file))?;
                        sb_sqlite::exec(&connection, &str_of(&a[0]))?;
                        Value::Undefined
                    }
                    "dump" => dump(&sb_js::path::normalize(&file)),
                    "initialize" => done(manager.initialize()?),
                    "recordBoot" => done(manager.record_boot()?),
                    "wasCrash" => manager.was_crash().into(),
                    "updateUptime" => {
                        manager.update_uptime(num(&a[0]));
                        Value::Undefined
                    }
                    "recordActivity" => {
                        manager.record_activity();
                        Value::Undefined
                    }
                    "incrementMessages" => {
                        manager.increment_messages();
                        Value::Undefined
                    }
                    "incrementTasks" => {
                        manager.increment_tasks();
                        Value::Undefined
                    }
                    "setProjectContext" => {
                        manager.set_project_context(a[0].as_str().unwrap().clone());
                        Value::Undefined
                    }
                    "recordShutdown" => done(manager.record_shutdown()?),
                    "getState" => as_json(state(manager.get_state())),
                    "flush" => done(manager.flush()?),
                    "close" => done(manager.close()?),
                    other => panic!("unknown call {other}"),
                })
            })();
            out.push(encode(&match result {
                Ok(value) => gave(value),
                Err(e) => thrown(e.name(), e.message(), dir.path()),
            }));
        }
        Outcome::ok(Value::Array(out))
    });
    assert!(report.total > 0);
}
