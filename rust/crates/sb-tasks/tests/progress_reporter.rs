//! `src/tasks/progress-reporter.test.ts`, over a real task manager.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_config::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode,
};
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelRichMessaging, IChannelSender, IChannelStreaming,
    MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_contracts::learning::feedback::response_attribution::{
    ResponseAttribution, RunResponse, WarnedRule,
};
use sb_contracts::tasks::types::{
    Task, TaskProgressKind, TaskProgressSignal, TaskProgressUpdate, TaskStatus,
};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_rt::sleep;
use sb_tasks::tasks::progress_reporter::{ProgressReporter, StagedRunResponses};
use sb_tasks::tasks::task_manager::{SubmitOptions, TaskManager};

use support::{Stores, js, run};

const BUILD: &str = "Investigate the failing build and fix it";

/// What the channel was asked to do.
#[derive(Default)]
struct Calls {
    typing: Vec<String>,
    text: Vec<(String, String)>,
    /// The attribution is inside an outer `Some` where options were passed.
    markdown: Vec<(String, String, Option<Option<ResponseAttribution>>)>,
    started: Vec<String>,
    updated: Vec<(String, String, String)>,
    finalized: Vec<(String, String, String)>,
}

struct Stub {
    streams: bool,
    calls: RefCell<Calls>,
}

impl Stub {
    fn new(streams: bool) -> Rc<Self> {
        Rc::new(Stub {
            streams,
            calls: RefCell::default(),
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for Stub {
    fn name(&self) -> String {
        "stub".to_owned()
    }
    async fn connect(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn disconnect(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn is_healthy(&self) -> bool {
        true
    }
}

impl IChannelReceiver for Stub {
    fn on_message(&self, _handler: MessageHandler) {}
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Stub {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        let entry = (chat_id.to_owned(), text.to_string());
        self.calls.borrow_mut().text.push(entry);
        Ok(())
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        let entry = (
            chat_id.to_owned(),
            markdown.to_string(),
            options.map(|o| o.response_attribution),
        );
        self.calls.borrow_mut().markdown.push(entry);
        Ok(())
    }
}

impl Channel for Stub {
    fn streaming(&self) -> Option<&dyn IChannelStreaming> {
        self.streams.then_some(self as &dyn IChannelStreaming)
    }
    fn rich_messaging(&self) -> Option<&dyn IChannelRichMessaging> {
        Some(self)
    }
}

impl IChannelAdapter for Stub {}

#[async_trait::async_trait(?Send)]
impl IChannelRichMessaging for Stub {
    async fn send_typing_indicator(&self, chat_id: &str) -> Result<(), AppError> {
        self.calls.borrow_mut().typing.push(chat_id.to_owned());
        Ok(())
    }
    async fn send_attachment(&self, _: &str, _: Attachment) -> Result<(), AppError> {
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelStreaming for Stub {
    async fn start_streaming_message(&self, chat_id: &str) -> Result<Option<String>, AppError> {
        self.calls.borrow_mut().started.push(chat_id.to_owned());
        Ok(Some("stream-1".to_owned()))
    }

    async fn update_streaming_message(
        &self,
        chat_id: &str,
        stream_id: &str,
        text: &JsString,
    ) -> Result<(), AppError> {
        let entry = (chat_id.to_owned(), stream_id.to_owned(), text.to_string());
        self.calls.borrow_mut().updated.push(entry);
        Ok(())
    }

    async fn finalize_streaming_message(
        &self,
        chat_id: &str,
        stream_id: &str,
        text: &JsString,
    ) -> Result<(), AppError> {
        let entry = (chat_id.to_owned(), stream_id.to_owned(), text.to_string());
        self.calls.borrow_mut().finalized.push(entry);
        Ok(())
    }
}

fn manager() -> (Stores, Rc<TaskManager>) {
    let stores = Stores::new();
    let (manager, _) = stores.manager();
    (stores, manager)
}

fn reporter(
    channel: &Rc<Stub>,
    manager: &Rc<TaskManager>,
    language: Option<ProgressLanguage>,
) -> Rc<ProgressReporter> {
    ProgressReporter::new(channel.clone(), manager.clone(), None, language, None)
}

fn create(manager: &TaskManager, prompt: &str, user: Option<&str>) -> Task {
    manager
        .submit(
            "chat-1",
            "cli",
            &js(prompt),
            SubmitOptions {
                user_id: user.map(str::to_owned),
                ..SubmitOptions::default()
            },
        )
        .unwrap()
}

fn signal(kind: &str, message: &str, summary: Option<&str>, files: &[&str]) -> TaskProgressUpdate {
    TaskProgressUpdate::Signal(TaskProgressSignal {
        kind: TaskProgressKind::parse(kind).unwrap(),
        message: js(message),
        user_summary: summary.map(js),
        reason: None,
        files: (!files.is_empty()).then(|| files.iter().map(|f| (*f).to_owned()).collect()),
        tool_names: None,
        delegation_type: None,
    })
}

fn update(text: &str) -> (String, String, String) {
    ("chat-1".to_owned(), "stream-1".to_owned(), text.to_owned())
}

#[test]
fn opens_the_initial_live_status_after_the_shorter_phase_driven_heartbeat_window() {
    run(async {
        let channel = Stub::new(false);
        let (_stores, manager) = manager();
        let _reporter = reporter(&channel, &manager, None);

        create(&manager, BUILD, None);

        assert_eq!(channel.calls.borrow().typing, ["chat-1"]);
        assert!(channel.calls.borrow().text.is_empty());

        sleep(19_999.0).await;
        assert!(channel.calls.borrow().text.is_empty());

        sleep(1.0).await;
        assert_eq!(
            channel.calls.borrow().text,
            [(
                "chat-1".to_owned(),
                "Stage: working. Last action: I'm moving through \"Investigate the failing build and fix it\". Next: I'll share the verified result once it is ready.".to_owned()
            )]
        );

        sleep(300_000.0).await;
        assert_eq!(channel.calls.borrow().text.len(), 1);
    });
}

#[test]
fn clears_heartbeat_timers_once_the_task_completes() {
    run(async {
        let channel = Stub::new(false);
        let (_stores, manager) = manager();
        let _reporter = reporter(&channel, &manager, None);

        let task = create(&manager, BUILD, None);
        sleep(20_000.0).await;
        assert_eq!(channel.calls.borrow().text.len(), 1);

        manager.complete(&task.id, &js("**Done**")).unwrap();
        {
            let calls = channel.calls.borrow();
            assert_eq!(calls.markdown.len(), 1);
            assert_eq!(calls.markdown[0].0, "chat-1");
            assert_eq!(calls.markdown[0].1, "**Done**");
            assert_eq!(calls.markdown[0].2, None);
        }

        sleep(300_000.0).await;
        assert_eq!(channel.calls.borrow().text.len(), 1);
    });
}

#[test]
fn clears_heartbeat_timers_when_the_task_is_paused_l2() {
    run(async {
        let channel = Stub::new(false);
        let (_stores, manager) = manager();
        let _reporter = reporter(&channel, &manager, None);

        let task = create(&manager, BUILD, None);
        sleep(10_000.0).await;
        assert!(channel.calls.borrow().text.is_empty());

        manager
            .update_status(&task.id, TaskStatus::Executing)
            .unwrap();
        assert!(manager.pause_task(&task.id).unwrap());
        sleep(300_000.0).await;

        assert!(channel.calls.borrow().text.is_empty());
    });
}

#[test]
fn updates_a_streaming_status_message_in_place_and_finalizes_it_on_blocked() {
    run(async {
        let channel = Stub::new(true);
        let (_stores, manager) = manager();
        let _reporter = reporter(&channel, &manager, Some(ProgressLanguage::Tr));

        let task = create(&manager, "console üzerinden errorlere bak ve çöz", None);
        sleep(20_000.0).await;

        assert_eq!(channel.calls.borrow().started, ["chat-1"]);
        assert!(channel.calls.borrow().updated.contains(&update(
            "Aşama: çalışma. Son aksiyon: \"console üzerinden errorlere bak ve çöz\" üzerinde ilerliyorum. Sıradaki adım: doğruladığım sonucu paylaşacağım."
        )));

        manager
            .add_progress(
                &task.id,
                &signal(
                    "editing",
                    "Running tools: file_edit",
                    None,
                    &[
                        "Assets/Game/UnityAdsService.cs",
                        "Assets/Game/GameController.cs",
                    ],
                ),
            )
            .unwrap();
        sleep(8_000.0).await;

        assert!(channel.calls.borrow().updated.contains(&update(
            "Aşama: düzenleme. Son aksiyon: UnityAdsService.cs ve GameController.cs üzerinde düzeltme uyguluyorum. Sıradaki adım: değişiklikleri hemen doğrulayacağım."
        )));

        manager.block(&task.id, &js("Blocked checkpoint")).unwrap();
        let calls = channel.calls.borrow();
        assert_eq!(calls.finalized, [update("")]);
        assert_eq!(
            calls.markdown,
            [("chat-1".to_owned(), "Blocked checkpoint".to_owned(), None)]
        );
    });
}

/// Progress that carries a summary opens the live status after 1.5 s.
async fn expect_early_status(message: &'static str, summary: &'static str) {
    let channel = Stub::new(true);
    let (_stores, manager) = manager();
    let _reporter = reporter(&channel, &manager, Some(ProgressLanguage::En));

    let task = create(&manager, BUILD, None);
    manager
        .add_progress(&task.id, &signal("analysis", message, Some(summary), &[]))
        .unwrap();

    sleep(1_499.0).await;
    assert!(channel.calls.borrow().started.is_empty());

    sleep(1.0).await;
    assert_eq!(channel.calls.borrow().started, ["chat-1"]);
    assert!(channel.calls.borrow().updated.contains(&update(summary)));
}

#[test]
fn opens_a_live_status_early_once_meaningful_progress_arrives() {
    run(expect_early_status(
        "Inspecting files",
        "Strada agent: inspecting the project state and surrounding evidence.",
    ));
}

#[test]
fn surfaces_a_kickoff_summary_shortly_after_execution_starts() {
    run(expect_early_status(
        "Task started",
        "Stage: inspection. Last action: I started a quick first pass over the relevant evidence. Next: I'll line up the first concrete intervention point.",
    ));
}

#[test]
fn disables_heartbeats_when_interaction_mode_is_standard() {
    run(async {
        let channel = Stub::new(false);
        let (_stores, manager) = manager();
        // The reporter reads no escalation policy, so any value stands in for "standard".
        let _reporter = ProgressReporter::new(
            channel.clone(),
            manager.clone(),
            Some(InteractionConfig {
                mode: InteractionMode::Standard,
                heartbeat_after_ms: 1_000.0,
                heartbeat_interval_ms: 1_000.0,
                escalation_policy: EscalationPolicy::HardBlockersOnly,
            }),
            None,
            None,
        );

        create(&manager, BUILD, None);
        sleep(10_000.0).await;

        assert!(channel.calls.borrow().text.is_empty());
    });
}

#[test]
fn dispose_removes_task_manager_listeners_and_clears_pending_heartbeat_timers() {
    run(async {
        let channel = Stub::new(false);
        let (_stores, manager) = manager();
        let reporter = reporter(&channel, &manager, None);

        let task = create(&manager, BUILD, None);
        assert!(manager.listener_count("task:created") > 0);

        reporter.dispose();

        assert_eq!(manager.listener_count("task:created"), 0);
        assert_eq!(manager.listener_count("task:completed"), 0);
        assert_eq!(manager.listener_count("task:paused"), 0);

        sleep(300_000.0).await;
        assert!(channel.calls.borrow().text.is_empty());

        manager.complete(&task.id, &js("**Done**")).unwrap();
        sleep(0.0).await;
        assert!(channel.calls.borrow().markdown.is_empty());
    });
}

#[test]
fn stop_is_an_alias_for_dispose() {
    run(async {
        let channel = Stub::new(false);
        let (_stores, manager) = manager();
        let reporter = reporter(&channel, &manager, None);
        assert!(manager.listener_count("task:created") > 0);

        reporter.stop();
        assert_eq!(manager.listener_count("task:created"), 0);
    });
}

#[derive(Default)]
struct Staged {
    entries: RefCell<HashMap<String, RunResponse>>,
    takes: Cell<u32>,
}

impl StagedRunResponses for Staged {
    fn take_for_run(&self, run_id: &str) -> Option<RunResponse> {
        self.takes.set(self.takes.get() + 1);
        self.entries.borrow_mut().remove(run_id)
    }
}

fn final_setup() -> (
    Stores,
    Rc<Stub>,
    Rc<TaskManager>,
    Rc<Staged>,
    Rc<ProgressReporter>,
) {
    let channel = Stub::new(false);
    let (stores, manager) = manager();
    let staged = Rc::new(Staged::default());
    let reporter = ProgressReporter::new(
        channel.clone(),
        manager.clone(),
        None,
        Some(ProgressLanguage::En),
        Some(staged.clone()),
    );
    (stores, channel, manager, staged, reporter)
}

#[test]
fn appends_the_staged_footer_and_sends_the_staged_attribution() {
    run(async {
        let (_stores, channel, manager, staged, reporter) = final_setup();
        let task = create(&manager, BUILD, Some("u1"));
        let attribution = ResponseAttribution {
            instinct_ids: vec!["a".to_owned()],
            warned_rules: vec![WarnedRule {
                instinct_id: "w".to_owned(),
                tool_name: "t".to_owned(),
            }],
            run_id: Some(task.id.clone()),
            requester_user_id: Some("u1".to_owned()),
        };
        staged.entries.borrow_mut().insert(
            task.id.clone(),
            RunResponse {
                attribution: attribution.clone(),
                footer: "⚠️ Learned rule warned before t: Rule".to_owned(),
            },
        );

        manager.complete(&task.id, &js("**Done**")).unwrap();

        assert_eq!(
            channel.calls.borrow().markdown,
            [(
                "chat-1".to_owned(),
                "**Done**\n\n⚠️ Learned rule warned before t: Rule".to_owned(),
                Some(Some(attribution))
            )]
        );
        reporter.dispose();
    });
}

#[test]
fn still_records_an_answer_with_nothing_staged_so_the_last_response_is_never_an_older_one() {
    run(async {
        let (_stores, channel, manager, _staged, reporter) = final_setup();
        let task = create(&manager, BUILD, Some("u1"));

        manager.block(&task.id, &js("Which scene?")).unwrap();

        let expected = ResponseAttribution {
            instinct_ids: Vec::new(),
            warned_rules: Vec::new(),
            run_id: Some(task.id),
            requester_user_id: Some("u1".to_owned()),
        };
        assert_eq!(
            channel.calls.borrow().markdown,
            [(
                "chat-1".to_owned(),
                "Which scene?".to_owned(),
                Some(Some(expected))
            )]
        );
        reporter.dispose();
    });
}
