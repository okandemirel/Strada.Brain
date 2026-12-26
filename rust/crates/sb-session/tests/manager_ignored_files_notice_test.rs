//! `orchestrator-session-manager.test.ts`, the once-per-process notice. The flags are the
//! process's, so this case has a binary of its own.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::rc::Rc;

use sb_session::agents::orchestrator_session_manager::{
    Session, SessionManager, SessionManagerDeps, reset_session_persistence_notices,
};
use support::{deps, manager, messages, parse};

#[test]
fn with_memory_disabled_ignores_session_files_and_says_so_once() {
    support::logger("info");
    sb_rt::run(async {
        reset_session_persistence_notices();
        let dir = sb_replay::TempDir::new().unwrap();
        let session = Session {
            messages: messages(&parse(
                r#"[{"role":"user","content":"remember this"},{"role":"assistant","content":"I will remember"}]"#,
            )),
            visible_messages: Some(Vec::new()),
            last_activity: sb_rt::date_now(),
            ..Session::default()
        };
        for chat in ["chat-a", "chat-b"] {
            std::fs::write(
                format!("{}/{chat}.json", dir.path()),
                SessionManager::serialize_session(&session).unwrap(),
            )
            .unwrap();
        }
        let no_memory = || -> Rc<SessionManager> {
            manager(SessionManagerDeps {
                sessions_dir: Some(dir.path()),
                ..deps()
            })
        };
        let first = no_memory();
        let a = first.get_or_create_session("chat-a").unwrap();
        assert!(a.borrow().messages.is_empty());
        let b = no_memory().get_or_create_session("chat-b").unwrap();
        assert!(b.borrow().messages.is_empty());

        let mut left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["chat-a.json", "chat-b.json"]);
        let notices = sb_log::get_log_ring_buffer()
            .iter()
            .filter(|e| {
                e.message
                    .to_string_lossy()
                    .contains("session files are ignored because memory is disabled")
            })
            .count();
        assert_eq!(notices, 1);
    })
    .expect("a runtime");
}
