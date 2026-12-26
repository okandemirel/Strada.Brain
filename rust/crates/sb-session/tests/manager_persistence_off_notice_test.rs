//! `session-disk-persistence.test.ts`, "with memory disabled". The notice is once per process,
//! so these cases have a binary of their own and run one at a time.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, PoisonError};

use sb_js::JsString;
use sb_js::json::Value;
use sb_session::agents::orchestrator_session_manager::{
    SessionManagerDeps, reset_session_persistence_notices,
};
use support::{MemoryStub, deps, manager};

/// The `vi.resetModules` of the original: the notices not yet logged, and no other case running.
fn fresh() -> MutexGuard<'static, ()> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let held = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    support::logger("info");
    reset_session_persistence_notices();
    held
}

/// The "persistence is off" lines logged after the first `from`.
fn notices(from: usize) -> Vec<String> {
    sb_log::get_log_ring_buffer()
        .iter()
        .skip(from)
        .map(|e| e.message.to_string_lossy())
        .filter(|m| m.to_lowercase().contains("session persistence is off"))
        .collect()
}

#[test]
fn writes_no_session_file_and_says_so_once_at_startup() {
    let _held = fresh();
    let before = sb_log::get_log_ring_buffer().len();
    sb_rt::run(async move {
        let dir = sb_replay::TempDir::new().unwrap();
        let no_memory = SessionManagerDeps {
            sessions_dir: Some(dir.path()),
            ..deps()
        };
        let sm = manager(no_memory.clone());
        manager(no_memory).dispose(); // a second agent's manager: no second notice
        let session = sm.get_or_create_session("chat-private").unwrap();
        sm.append_visible_user_message(&session, Value::from("keep this between us"));
        sm.append_visible_assistant_message(&session, &JsString::from("understood"));
        let messages = session.borrow().messages.clone();
        sm.persist_session_to_memory("chat-private", &messages, true, None, None)
            .expect("the call")
            .await
            .unwrap();
        sb_rt::sleep(20.0).await; // the disk write is fire-and-forget

        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let said = notices(before);
        assert_eq!(said.len(), 1);
        assert!(said[0].to_lowercase().contains("memory is disabled"));
        sm.dispose().await;
    })
    .expect("a runtime");
}

#[test]
fn with_memory_enabled_there_is_no_such_notice() {
    let _held = fresh();
    let before = sb_log::get_log_ring_buffer().len();
    sb_rt::run(async move {
        let dir = sb_replay::TempDir::new().unwrap();
        manager(SessionManagerDeps {
            sessions_dir: Some(dir.path()),
            memory_manager: Some(Rc::new(MemoryStub::default())),
            ..deps()
        })
        .dispose();
        assert!(notices(before).is_empty());
    })
    .expect("a runtime");
}
