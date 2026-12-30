//! `src/tasks/provider-bench-notice.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::cell::{Cell, RefCell};

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::tasks::types::Task;
use sb_js::JsString;
use sb_providers::agents::providers::provider_health::CredentialBenchEvent;
use sb_tasks::tasks::provider_bench_notice::{
    BenchTasks, announce_credential_bench, build_provider_bench_notice,
};

use support::{js, run, task};

const EN_PROMPT: &str = "Draft the quarterly bakery inventory report";
const TR_PROMPT: &str = "Fırın envanter raporunu hazırla ve tedarikçi özetini ekle";

fn event(continuing_on: Option<Option<&str>>) -> CredentialBenchEvent {
    CredentialBenchEvent {
        provider: "Alpha".to_owned(),
        reason: js("401 invalid key"),
        benched_for_ms: 8.0 * 3_600_000.0,
        continuing_on: continuing_on.map(|seat| seat.map(str::to_owned)),
    }
}

/// The sentence and the note.
fn notice(prompt: &str, event: &CredentialBenchEvent) -> (String, String) {
    let notice = build_provider_bench_notice(&js(prompt), event);
    (notice.sentence.to_string(), notice.note.to_string())
}

#[test]
fn says_which_seat_why_for_how_long_and_who_carries_on_in_english() {
    assert_eq!(
        notice(EN_PROMPT, &event(Some(Some("Beta")))),
        (
            "Alpha's key was refused, so it is set aside for this session (8 h); the work continues on Beta.".to_owned(),
            "Provider Alpha benched for 8 h after its key was refused; the work continues on Beta. Error: 401 invalid key".to_owned(),
        )
    );
}

#[test]
fn follows_the_tasks_language() {
    assert_eq!(
        notice(TR_PROMPT, &event(Some(Some("Beta")))).0,
        "Alpha anahtarı reddedildi, bu oturum boyunca (8 saat) devre dışı; iş Beta ile sürüyor."
    );
}

#[test]
fn says_plainly_that_no_provider_is_left_only_when_the_caller_knows_none_is() {
    assert_eq!(
        notice(EN_PROMPT, &event(Some(None))).0,
        "Alpha's key was refused, so it is set aside for this session (8 h); no other provider is left to continue the work."
    );
    assert!(
        notice(TR_PROMPT, &event(Some(None)))
            .0
            .contains("başka sağlayıcı kalmadı")
    );
}

#[test]
fn says_nothing_about_who_carries_on_when_the_caller_cannot_tell() {
    assert_eq!(
        notice(EN_PROMPT, &event(None)),
        (
            "Alpha's key was refused, so it is set aside for this session (8 h).".to_owned(),
            "Provider Alpha benched for 8 h after its key was refused. Error: 401 invalid key"
                .to_owned(),
        )
    );
    assert_eq!(
        notice(TR_PROMPT, &event(None)).0,
        "Alpha anahtarı reddedildi, bu oturum boyunca (8 saat) devre dışı."
    );
}

#[derive(Default)]
struct Manager {
    tasks: Vec<Task>,
    progress: RefCell<Vec<String>>,
    write_throws: Cell<bool>,
}

impl BenchTasks for Manager {
    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        Ok(self.tasks.clone())
    }

    fn add_progress(&self, task_id: &str, _note: &JsString) -> Result<(), AppError> {
        if self.write_throws.get() {
            return Err(AppError::new("storage closed"));
        }
        self.progress.borrow_mut().push(task_id.to_owned());
        Ok(())
    }
}

/// The chats told, and whether sending fails.
#[derive(Default)]
struct Sender {
    sent: RefCell<Vec<String>>,
    failing: Cell<bool>,
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Sender {
    async fn send_text(&self, chat_id: &str, _text: &JsString) -> Result<(), AppError> {
        if self.failing.get() {
            return Err(AppError::new("socket closed"));
        }
        self.sent.borrow_mut().push(chat_id.to_owned());
        Ok(())
    }

    async fn send_markdown(
        &self,
        _chat_id: &str,
        _markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

fn manager(tasks: &[(&str, &str, &str)]) -> Manager {
    Manager {
        tasks: tasks
            .iter()
            .map(|(id, chat, channel)| Task {
                chat_id: (*chat).to_owned(),
                channel_type: (*channel).to_owned(),
                prompt: js(EN_PROMPT),
                ..task(id)
            })
            .collect(),
        ..Manager::default()
    }
}

#[test]
fn records_the_note_on_every_active_task_and_tells_each_chat_once() {
    run(async {
        let sender = Sender::default();
        let manager = manager(&[
            ("t1", "chat-1", "web"),
            ("t2", "chat-1", "web"),
            ("t3", "chat-2", "web"),
        ]);
        announce_credential_bench(&sender, &manager, &event(Some(Some("Beta"))))
            .await
            .unwrap();
        assert_eq!(*manager.progress.borrow(), ["t1", "t2", "t3"]);
        assert_eq!(*sender.sent.borrow(), ["chat-1", "chat-2"]);
    });
}

#[test]
fn records_the_note_but_tells_nobody_on_a_daemon_run_no_person_reads_that_chat() {
    run(async {
        let sender = Sender::default();
        let manager = manager(&[("d1", "daemon-chat", "daemon")]);
        announce_credential_bench(&sender, &manager, &event(Some(Some("Beta"))))
            .await
            .unwrap();
        assert_eq!(manager.progress.borrow().len(), 1);
        assert!(sender.sent.borrow().is_empty());
    });
}

#[test]
fn still_tells_the_chat_when_the_record_write_throws_and_never_rejects_when_the_send_fails() {
    run(async {
        let sender = Sender::default();
        let manager = manager(&[("t1", "chat-1", "web")]);
        manager.write_throws.set(true);
        let event = event(Some(Some("Beta")));
        announce_credential_bench(&sender, &manager, &event)
            .await
            .unwrap();
        assert_eq!(sender.sent.borrow().len(), 1);
        sender.failing.set(true);
        assert!(
            announce_credential_bench(&sender, &manager, &event)
                .await
                .is_ok()
        );
    });
}
