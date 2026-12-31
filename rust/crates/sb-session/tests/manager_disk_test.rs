//! `session-disk-persistence.test.ts`, "session disk persistence (ORC-16)".
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use sb_js::JsString;
use sb_js::json::Value;
use sb_session::agents::message::Message;
#[cfg(unix)]
use sb_session::agents::message::content;
use sb_session::agents::orchestrator_session_manager::{
    SessionManager, SessionManagerDeps, SessionRef,
};
use support::{MemoryStub, deps, manager};

fn world<F: Future<Output = ()> + 'static>(test: F) {
    support::logger("debug");
    sb_rt::run(test).expect("a runtime");
}

fn disk(dir: &str) -> (Rc<MemoryStub>, Rc<SessionManager>) {
    let memory = Rc::new(MemoryStub::default());
    // The store settles on a later tick, like the real one: the disk write runs after it.
    memory.store_delay_ms.set(5.0);
    let sm = manager(SessionManagerDeps {
        sessions_dir: Some(dir.to_owned()),
        memory_manager: Some(memory.clone()),
        ..deps()
    });
    (memory, sm)
}

fn talk(sm: &SessionManager, chat: &str, said: &str, answered: &str) -> SessionRef {
    let session = sm.get_or_create_session(chat).unwrap();
    sm.append_visible_user_message(&session, Value::from(said));
    sm.append_visible_assistant_message(&session, &JsString::from(answered));
    session
}

fn files(dir: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// `vi.waitFor`.
async fn until(mut done: impl FnMut() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        sb_rt::sleep(2.0).await;
    }
    panic!("never happened");
}

async fn persist(sm: &Rc<SessionManager>, chat: &str, messages: Vec<Message>) {
    sm.persist_session_to_memory(chat, &messages, true, None, None)
        .expect("the call")
        .await
        .unwrap();
}

fn expire(session: &SessionRef) {
    session.borrow_mut().last_activity = sb_rt::date_now() - 2.0 * 3_600_000.0;
}

#[test]
fn writes_an_expiring_sessions_final_state() {
    world(async {
        let dir = sb_replay::TempDir::new().unwrap();
        let (_, sm) = disk(&dir.path());
        let session = talk(
            &sm,
            "chat-expiring",
            "remember the castle module",
            "noted: castle module",
        );
        expire(&session);

        assert_eq!(
            sm.cleanup_sessions(Some(3_600_000.0)).unwrap(),
            ["chat-expiring"]
        );
        assert!(!sm.sessions.borrow().contains_key("chat-expiring"));

        let path = format!("{}/chat-expiring.json", dir.path());
        until(|| Path::new(&path).exists()).await;
        sm.dispose();
    });
}

#[cfg(unix)] // only the ulimit test uses it
const CHILD: &str = "SB_SESSION_FSIZE_CHILD";

#[cfg(unix)] // only the ulimit test uses it
/// The second write of the case below, in a process whose files cannot grow past one block.
async fn failing_write() {
    let dir = sb_replay::TempDir::new().unwrap();
    let (_, sm) = disk(&dir.path());
    let session = talk(&sm, "chat-crash", "first turn", "first answer");
    let messages = session.borrow().messages.clone();
    persist(&sm, "chat-crash", messages).await;
    let path = format!("{}/chat-crash.json", dir.path());
    until(|| Path::new(&path).exists()).await;

    talk(
        &sm,
        "chat-crash",
        &"second turn ".repeat(400),
        "second answer",
    );
    let messages = session.borrow().messages.clone();
    persist(&sm, "chat-crash", messages).await;
    let failures = || {
        sb_log::get_log_ring_buffer()
            .into_iter()
            .filter(|e| e.message.to_string_lossy() == "Session disk persist failed")
            .count()
    };
    until(|| failures() > 0 && !files(&dir.path()).iter().any(|f| f.ends_with(".tmp"))).await;
    assert_eq!(failures(), 1);

    let (_, again) = disk(&dir.path());
    let restored = again.get_or_create_session("chat-crash").unwrap();
    let contents: Vec<Value> = restored
        .borrow()
        .messages
        .iter()
        .map(|m| content(m).clone())
        .collect();
    assert_eq!(
        contents,
        [Value::from("first turn"), Value::from("first answer")]
    );
    sm.dispose().await;
}

/// A write that dies part-way, as on a full disk: `ulimit -f` lets some bytes land and then
/// fails the write. The limit is the process's, so the body runs in a child of its own.
#[cfg(unix)]
#[test]
fn a_write_that_fails_part_way_leaves_the_previous_file_intact() {
    if std::env::var_os(CHILD).is_some() {
        world(failing_write());
        return;
    }
    let child = std::process::Command::new("sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 1; exec \"$0\" \"$@\""])
        .arg(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "a_write_that_fails_part_way_leaves_the_previous_file_intact",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .output()
        .expect("a child");
    let out = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && out.contains("1 passed"),
        "{out}\n{}",
        String::from_utf8_lossy(&child.stderr)
    );
}

#[test]
fn dispose_resolves_only_after_a_finished_runs_write_has_landed() {
    world(async {
        let dir = sb_replay::TempDir::new().unwrap();
        let (_, sm) = disk(&dir.path());
        let session = talk(&sm, "chat-run-end", "build the castle", "castle built");
        let visible = sm.get_visible_transcript(&session);
        persist(&sm, "chat-run-end", visible).await;

        sm.dispose().await;

        assert_eq!(files(&dir.path()), ["chat-run-end.json"]);
    });
}

#[test]
fn dispose_resolves_only_after_an_evicted_sessions_writes_have_landed() {
    world(async {
        let dir = sb_replay::TempDir::new().unwrap();
        let (memory, sm) = disk(&dir.path());
        let session = talk(&sm, "chat-evicted", "remember the tower", "noted: tower");
        expire(&session);
        assert_eq!(
            sm.cleanup_sessions(Some(3_600_000.0)).unwrap(),
            ["chat-evicted"]
        );

        sm.dispose().await;

        assert_eq!(*memory.stored.borrow(), ["chat-evicted"]);
        assert_eq!(files(&dir.path()), ["chat-evicted.json"]);
    });
}

#[test]
fn stale_cleanup_also_removes_an_interrupted_writes_temp_file() {
    world(async {
        let dir = sb_replay::TempDir::new().unwrap();
        let (_, sm) = disk(&dir.path());
        // Written after the manager's own startup cleanup, so the call below is what removes it.
        let stale = format!("{}/chat-x.json.0f0f.tmp", dir.path());
        std::fs::write(&stale, "{\"mess").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(48 * 3600))
            .unwrap();

        sm.cleanup_stale_sessions().unwrap();

        assert!(!Path::new(&stale).exists());
    });
}
