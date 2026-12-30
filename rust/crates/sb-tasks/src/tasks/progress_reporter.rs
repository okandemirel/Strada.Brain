//! `tasks/progress-reporter.ts`: task completion, failure and block updates to the channel. In
//! silent-first mode one transient status message is opened for a long task and updated in place.

mod narrative;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_config::config::config_types::defaults::DEFAULT_INTERACTION_CONFIG;
use sb_config::config::config_types::types::tasks::{InteractionConfig, InteractionMode};
use sb_contracts::channels::channel_core_interface::{SendMarkdownOptions, send_channel_notice};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::learning::feedback::response_attribution::{ResponseAttribution, RunResponse};
use sb_contracts::tasks::types::{Task, TaskProgressKind, TaskProgressUpdate};
use sb_goals::tasks::progress_signals::{ProgressLanguage, build_task_progress_summary};
use sb_js::JsString;
use sb_js::number::js_min;
use sb_learning::learning::feedback::response_attribution::{
    ResponseAttributionLedger, append_warning_footer_js,
};
use sb_rt::{Thrown, TimerHandle, date_now, detach, set_timeout, start};
use sb_values::utils::error_messages::classify_task_error_message;

use crate::js::{Level, awaited, log};
use crate::tasks::task_manager::{TaskEvent, TaskManager};

/// Where a background run leaves its final response's attribution and warning footer for the
/// task system to deliver (LRN-20b).
pub trait StagedRunResponses {
    fn take_for_run(&self, run_id: &str) -> Option<RunResponse>;
}

impl StagedRunResponses for ResponseAttributionLedger {
    fn take_for_run(&self, run_id: &str) -> Option<RunResponse> {
        ResponseAttributionLedger::take_for_run(self, run_id)
    }
}

#[derive(Default)]
struct HeartbeatState {
    chat_id: Option<String>,
    timeout: Option<TimerHandle>,
    early_timeout: Option<TimerHandle>,
    scheduled_update: Option<TimerHandle>,
    live: bool,
    stream_id: Option<String>,
    last_progress: Option<TaskProgressUpdate>,
    last_summary: Option<JsString>,
    last_sent_at: Option<f64>,
}

type State = Rc<RefCell<HeartbeatState>>;

const STREAMING_UPDATE_THROTTLE_MS: f64 = 4_000.0;
const FALLBACK_UPDATE_THROTTLE_MS: f64 = 60_000.0;
const EARLY_PROGRESS_HEARTBEAT_MS: f64 = 1_500.0;
const EARLY_GOAL_HEARTBEAT_MS: f64 = 750.0;
const PHASE_DRIVEN_INITIAL_HEARTBEAT_MS: f64 = 20_000.0;

pub struct ProgressReporter {
    channel: Rc<dyn IChannelAdapter>,
    interaction: InteractionConfig,
    heartbeats: RefCell<HashMap<String, State>>,
    default_language: ProgressLanguage,
    last_narrative_at: Cell<f64>,
    task_manager: Rc<TaskManager>,
    /// Kept so that `dispose` can remove them from the manager.
    listeners: RefCell<Vec<(&'static str, u64)>>,
    run_responses: Option<Rc<dyn StagedRunResponses>>,
}

fn failure(error: &sb_contracts::AppError) -> JsString {
    error.message.as_str().into()
}

impl ProgressReporter {
    pub fn new(
        channel: Rc<dyn IChannelAdapter>,
        task_manager: Rc<TaskManager>,
        interaction: Option<InteractionConfig>,
        default_language: Option<ProgressLanguage>,
        run_responses: Option<Rc<dyn StagedRunResponses>>,
    ) -> Rc<Self> {
        let reporter = Rc::new(ProgressReporter {
            channel,
            interaction: interaction.unwrap_or(DEFAULT_INTERACTION_CONFIG),
            heartbeats: RefCell::default(),
            default_language: default_language.unwrap_or_default(),
            last_narrative_at: Cell::new(0.0),
            task_manager,
            listeners: RefCell::default(),
            run_responses,
        });
        reporter.setup_listeners();
        reporter
    }

    fn setup_listeners(self: &Rc<Self>) {
        for event in [
            "task:created",
            "task:progress",
            "task:completed",
            "task:failed",
            "task:blocked",
            "task:cancelled",
            // Resume mints a NEW task id, so no terminal event ever arrives for a paused id.
            "task:paused",
        ] {
            let reporter = self.clone();
            let id = self
                .task_manager
                .on(event, move |event| reporter.on_event(event));
            self.listeners.borrow_mut().push((event, id));
        }
    }

    fn on_event(self: &Rc<Self>, event: &TaskEvent) -> Result<(), sb_contracts::AppError> {
        let status = || {
            self.task_manager
                .get_status(event.task_id())
                .map_err(crate::Error::into_app)
        };
        match event {
            TaskEvent::Created(task) => self.report_created(task),
            TaskEvent::Progress { message, .. } => {
                if let Some(task) = status()? {
                    self.report_progress(&task, message);
                }
            }
            TaskEvent::Completed { result, .. } => {
                if let Some(task) = status()? {
                    self.report_completed(&task, result);
                }
            }
            TaskEvent::Failed { error, .. } => {
                if let Some(task) = status()? {
                    self.report_failed(&task, error);
                }
            }
            TaskEvent::Blocked { result, .. } => {
                if let Some(task) = status()? {
                    self.report_blocked(&task, result);
                }
            }
            TaskEvent::Cancelled { .. } => {
                if let Some(task) = status()? {
                    // Suppressed: cancellation is internal state.
                    self.clear_heartbeat(&task.id, true);
                }
            }
            TaskEvent::Paused { task_id } => self.clear_heartbeat(task_id, true),
            TaskEvent::Status { .. } => {}
        }
        Ok(())
    }

    /// Removes the listeners and clears every pending timer.
    pub fn dispose(&self) {
        let listeners = std::mem::take(&mut *self.listeners.borrow_mut());
        for (event, id) in listeners {
            self.task_manager.off(event, id);
        }
        let ids: Vec<String> = self.heartbeats.borrow().keys().cloned().collect();
        for id in ids {
            self.clear_heartbeat(&id, false);
        }
    }

    /// Alias for [`Self::dispose`].
    pub fn stop(&self) {
        self.dispose();
    }

    fn report_created(self: &Rc<Self>, task: &Task) {
        self.send_typing(&task.chat_id);
        self.schedule_heartbeat(task);
    }

    fn report_progress(self: &Rc<Self>, task: &Task, message: &TaskProgressUpdate) {
        // Keep the typing indicator alive during long tasks.
        self.send_typing(&task.chat_id);
        let state = self.heartbeat_state(&task.id);
        state.borrow_mut().last_progress = Some(message.clone());
        self.schedule_early_heartbeat(task, &state, message);
        let live = state.borrow().live;
        if live {
            self.live_status(task.clone(), state, false);
        }
    }

    fn send_typing(&self, chat_id: &str) {
        if self.channel.rich_messaging().is_some() {
            let channel = self.channel.clone();
            let chat_id = chat_id.to_owned();
            start(async move {
                if let Some(rich) = channel.rich_messaging() {
                    // A failed indicator is ignored.
                    let _ = rich.send_typing_indicator(&chat_id).await;
                }
            });
        }
    }

    fn report_completed(&self, task: &Task, result: &JsString) {
        self.clear_heartbeat(&task.id, true);
        self.send_answer(task, result);
    }

    fn report_failed(&self, task: &Task, error: &JsString) {
        self.clear_heartbeat(&task.id, true);
        // A failure message is a notice, not an answer.
        self.send_notice(&task.chat_id, classify_task_error_message(error));
        log(
            Level::Error,
            "Task failed",
            [
                ("taskId", task.id.as_str().into()),
                ("error", error.clone().into()),
            ],
        );
    }

    fn report_blocked(&self, task: &Task, result: &JsString) {
        self.clear_heartbeat(&task.id, true);
        self.send_answer(task, result);
    }

    /// The run's answer ends with the footer naming any learned warnings that fired, and is sent
    /// with the attribution a reaction on it resolves to.
    fn send_answer(&self, task: &Task, result: &JsString) {
        let Some(run_responses) = &self.run_responses else {
            self.send_to_channel(&task.chat_id, result.clone(), None);
            return;
        };
        let staged = run_responses.take_for_run(&task.id);
        let (attribution, footer) = match staged {
            Some(staged) => (staged.attribution, staged.footer),
            None => (
                ResponseAttribution {
                    instinct_ids: Vec::new(),
                    warned_rules: Vec::new(),
                    run_id: Some(task.id.clone()),
                    requester_user_id: task.user_id.clone().filter(|id| !id.is_empty()),
                },
                String::new(),
            ),
        };
        self.send_to_channel(
            &task.chat_id,
            append_warning_footer_js(result, &footer),
            Some(SendMarkdownOptions {
                response_attribution: Some(attribution),
            }),
        );
    }

    fn phase_driven(&self) -> bool {
        self.interaction.mode == InteractionMode::PhaseDriven
    }

    fn heartbeats_off(&self) -> bool {
        !matches!(
            self.interaction.mode,
            InteractionMode::SilentFirst | InteractionMode::PhaseDriven
        ) || self.interaction.heartbeat_after_ms <= 0.0
    }

    fn schedule_heartbeat(self: &Rc<Self>, task: &Task) {
        self.clear_heartbeat(&task.id, false);

        if self.heartbeats_off() {
            return;
        }

        let state = self.heartbeat_state(&task.id);
        state.borrow_mut().chat_id = Some(task.chat_id.clone());
        let after = self.interaction.heartbeat_after_ms;
        let after = if self.phase_driven() {
            js_min(after, PHASE_DRIVEN_INITIAL_HEARTBEAT_MS)
        } else {
            after
        };
        let reporter = self.clone();
        let task = task.clone();
        let timer = set_timeout(after, move || {
            let Some(current) = reporter.current(&task.id) else {
                return;
            };
            current.borrow_mut().live = true;
            reporter.live_status(task, current, true);
        });
        timer.unref();
        state.borrow_mut().timeout = Some(timer);
    }

    fn schedule_early_heartbeat(
        self: &Rc<Self>,
        task: &Task,
        state: &State,
        message: &TaskProgressUpdate,
    ) {
        {
            let state = state.borrow();
            if state.live || state.early_timeout.is_some() {
                return;
            }
        }
        if self.heartbeats_off() {
            return;
        }

        let goal =
            matches!(message, TaskProgressUpdate::Signal(s) if s.kind == TaskProgressKind::Goal);
        let delay = if goal {
            EARLY_GOAL_HEARTBEAT_MS
        } else {
            EARLY_PROGRESS_HEARTBEAT_MS
        };
        let delay = js_min(delay, self.interaction.heartbeat_after_ms);
        let reporter = self.clone();
        let task = task.clone();
        let timer = set_timeout(delay, move || {
            let Some(current) = reporter.current(&task.id) else {
                return;
            };
            {
                let mut current = current.borrow_mut();
                current.early_timeout = None;
                current.live = true;
                if let Some(timeout) = current.timeout.take() {
                    timeout.clear();
                }
            }
            reporter.live_status(task, current, true);
        });
        timer.unref();
        state.borrow_mut().early_timeout = Some(timer);
    }

    fn clear_heartbeat(&self, task_id: &str, finalize_stream: bool) {
        let Some(state) = self.current(task_id) else {
            return;
        };
        let (timers, stream) = {
            let state = state.borrow();
            let timers = [
                state.timeout.clone(),
                state.early_timeout.clone(),
                state.scheduled_update.clone(),
            ];
            let stream = state
                .stream_id
                .clone()
                .filter(|id| !id.is_empty())
                .zip(state.chat_id.clone().filter(|id| !id.is_empty()));
            (timers, stream)
        };
        for timer in timers.into_iter().flatten() {
            timer.clear();
        }
        if finalize_stream
            && let Some((stream_id, chat_id)) = stream
            && self.channel.streaming().is_some()
        {
            let channel = self.channel.clone();
            let task_id = task_id.to_owned();
            detach("ProgressReporter.clearHeartbeat", async move {
                let finalized = start(async move {
                    match channel.streaming() {
                        Some(streaming) => {
                            streaming
                                .finalize_streaming_message(&chat_id, &stream_id, &JsString::new())
                                .await
                        }
                        None => Ok(()),
                    }
                });
                if let Err(error) = finalized.await {
                    log(
                        Level::Debug,
                        "Failed to finalize transient progress stream",
                        [
                            ("taskId", task_id.as_str().into()),
                            ("error", failure(&error).into()),
                        ],
                    );
                }
                Ok::<(), Thrown>(())
            });
        }
        let gone = self.heartbeats.borrow_mut().remove(task_id);
        drop(gone);
    }

    fn current(&self, task_id: &str) -> Option<State> {
        self.heartbeats.borrow().get(task_id).cloned()
    }

    fn heartbeat_state(&self, task_id: &str) -> State {
        self.heartbeats
            .borrow_mut()
            .entry(task_id.to_owned())
            .or_default()
            .clone()
    }

    /// `void this.maybeSendLiveStatus(task, state, force)`.
    fn live_status(self: &Rc<Self>, task: Task, state: State, force: bool) {
        let reporter = self.clone();
        detach("ProgressReporter.maybeSendLiveStatus", async move {
            reporter.maybe_send_live_status(task, state, force).await;
            Ok::<(), Thrown>(())
        });
    }

    async fn maybe_send_live_status(self: Rc<Self>, task: Task, state: State, force: bool) {
        // In phase-driven mode, skip the heartbeat if the narrative pipeline was recently active.
        if self.narrative_recently_active() {
            return;
        }
        let summary = build_task_progress_summary(
            &task.title,
            &task.prompt,
            state.borrow().last_progress.as_ref(),
            self.default_language,
            None,
        );
        if summary.is_empty() {
            return;
        }

        let now = date_now();
        let streaming = self.channel.streaming().is_some();
        let throttle = if streaming {
            STREAMING_UPDATE_THROTTLE_MS
        } else {
            FALLBACK_UPDATE_THROTTLE_MS
        };
        if !force && state.borrow().last_summary.as_ref() == Some(&summary) {
            return;
        }
        let sent_at = state.borrow().last_sent_at.filter(|at| *at != 0.0);
        if !force
            && let Some(sent_at) = sent_at
            && now - sent_at < throttle
        {
            let remaining = throttle - (now - sent_at);
            if let Some(timer) = &state.borrow().scheduled_update {
                timer.clear();
            }
            let reporter = self.clone();
            let task_id = task.id.clone();
            let timer = set_timeout(remaining, move || {
                let Some(current) = reporter.current(&task_id) else {
                    return;
                };
                current.borrow_mut().scheduled_update = None;
                reporter.live_status(task, current, true);
            });
            timer.unref();
            state.borrow_mut().scheduled_update = Some(timer);
            return;
        }

        {
            let mut state = state.borrow_mut();
            if let Some(timer) = state.scheduled_update.take() {
                timer.clear();
            }
            state.last_summary = Some(summary.clone());
            state.last_sent_at = Some(now);
        }

        let chat_id = task.chat_id;
        if streaming {
            let reporter = self.clone();
            start(async move {
                reporter
                    .send_streaming_status(chat_id, state, summary)
                    .await;
            })
            .await;
            return;
        }

        // Non-streaming progress summary: a transient status notice, not the answer.
        if let Err(error) = awaited(send_channel_notice(&*self.channel, &chat_id, &summary)).await {
            log(
                Level::Debug,
                "Failed to send progress status update",
                [
                    ("chatId", chat_id.as_str().into()),
                    ("error", failure(&error).into()),
                ],
            );
        }
    }

    async fn send_streaming_status(
        self: Rc<Self>,
        chat_id: String,
        state: State,
        summary: JsString,
    ) {
        let Some(streaming) = self.channel.streaming() else {
            return;
        };
        let sent = async {
            let mut stream_id = state.borrow().stream_id.clone().filter(|id| !id.is_empty());
            if stream_id.is_none() {
                let started = awaited(streaming.start_streaming_message(&chat_id)).await?;
                state.borrow_mut().stream_id.clone_from(&started);
                stream_id = started.filter(|id| !id.is_empty());
            }
            let Some(stream_id) = stream_id else {
                return awaited(send_channel_notice(&*self.channel, &chat_id, &summary)).await;
            };
            awaited(streaming.update_streaming_message(&chat_id, &stream_id, &summary)).await
        }
        .await;
        if let Err(error) = sent {
            log(
                Level::Debug,
                "Failed to stream progress status update",
                [
                    ("chatId", chat_id.as_str().into()),
                    ("error", failure(&error).into()),
                ],
            );
            let _ = awaited(send_channel_notice(&*self.channel, &chat_id, &summary)).await;
        }
    }

    /// Delivers a completion or block result, the real answer, as markdown.
    fn send_to_channel(
        &self,
        chat_id: &str,
        message: JsString,
        options: Option<SendMarkdownOptions>,
    ) {
        let channel = self.channel.clone();
        let chat_id = chat_id.to_owned();
        detach("ProgressReporter.sendToChannel", async move {
            let sent = {
                let chat_id = chat_id.clone();
                start(async move { channel.send_markdown(&chat_id, &message, options).await })
            };
            if let Err(error) = sent.await {
                log(
                    Level::Error,
                    "Failed to send progress update",
                    [
                        ("chatId", chat_id.as_str().into()),
                        ("error", failure(&error).into()),
                    ],
                );
            }
            Ok::<(), Thrown>(())
        });
    }

    /// Delivers a status or error notice as a system message.
    fn send_notice(&self, chat_id: &str, message: JsString) {
        let channel = self.channel.clone();
        let chat_id = chat_id.to_owned();
        detach("ProgressReporter.sendNoticeToChannel", async move {
            let sent = {
                let chat_id = chat_id.clone();
                start(async move { send_channel_notice(&*channel, &chat_id, &message).await })
            };
            if let Err(error) = sent.await {
                log(
                    Level::Error,
                    "Failed to send progress notice",
                    [
                        ("chatId", chat_id.as_str().into()),
                        ("error", failure(&error).into()),
                    ],
                );
            }
            Ok::<(), Thrown>(())
        });
    }
}
