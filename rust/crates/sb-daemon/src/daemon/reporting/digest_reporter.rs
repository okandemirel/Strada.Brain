//! `daemon/reporting/digest-reporter.ts`: the periodic summary, its delta state in daemon.db and
//! the cron job that sends it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::channels::channel_core_interface::IChannelSender;
use sb_contracts::config::subsystem_config_types::DigestConfig;
use sb_contracts::daemon::daemon_events::{DaemonEvent, DigestSentEvent};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::number::{number_to_string, to_fixed, to_number};
use sb_log::Logger;
use sb_log::logger::{Meta, error_value};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::{Emit, Thrown, TimerHandle, date_now, detach, set_timeout, start};

use super::digest_formatter::{
    DigestDeltas, DigestError, DigestSnapshot, DigestTrigger, format_digest, truncate_for_channel,
};
use crate::croner::Cron;
use crate::daemon::error::DaemonError;

/// What `metricsStorage.getAggregation({})` answers, as far as the digest reads it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DigestAggregation {
    pub success_count: f64,
    pub failure_count: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DigestLearningStats {
    pub instinct_count: f64,
    pub active_instinct_count: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DigestBudgetUsage {
    pub used_usd: f64,
    pub limit_usd: Option<f64>,
}

/// An `Err` is what the source threw; the digest goes without it.
pub type DigestSource<T> = Rc<dyn Fn() -> Result<T, AppError>>;

/// `deps.logger`, as far as the reporter calls it.
pub trait DigestLogger {
    fn warn(&self, message: &str, meta: Option<Meta>);
    fn error(&self, message: &str, meta: Option<Meta>);
}

impl DigestLogger for Logger {
    fn warn(&self, message: &str, meta: Option<Meta>) {
        // A log call never fails its caller.
        let _ = Logger::warn(self, message, meta);
    }

    fn error(&self, message: &str, meta: Option<Meta>) {
        let _ = Logger::error(self, message, meta);
    }
}

pub struct DigestReporterDeps {
    pub config: DigestConfig,
    /// `daemonConfig.timezone`.
    pub daemon_timezone: String,
    pub storage: Rc<DaemonStorage>,
    pub channel_sender: Option<Rc<dyn IChannelSender>>,
    pub chat_id: Option<String>,
    pub channel_type: Option<String>,
    pub event_bus: Rc<dyn Emit<DaemonEvent>>,
    pub metrics_storage: Option<DigestSource<DigestAggregation>>,
    pub learning_storage: Option<DigestSource<DigestLearningStats>>,
    pub budget_tracker: Option<DigestSource<DigestBudgetUsage>>,
    pub dashboard_port: Option<f64>,
    pub logger: Rc<dyn DigestLogger>,
}

/// What `send_digest` did: the digest, and whether anyone received it (and if not, why).
#[derive(Clone, Debug, PartialEq)]
pub struct DigestDelivery {
    pub markdown: JsString,
    pub delivered: bool,
    pub reason: Option<String>,
}

/// One `new Cron(schedule, { timezone }, fn)`.
struct Job {
    cron: Cron,
    /// The zone is a named one: `CronDate.getTime` then drops the milliseconds.
    zoned: bool,
    current_run: Cell<Option<f64>>,
    killed: Cell<bool>,
    timer: RefCell<Option<TimerHandle>>,
}

/// `croner`'s `maxDelay`: no timer is armed for longer.
const MAX_DELAY_MS: f64 = 30_000.0;

struct Inner {
    deps: DigestReporterDeps,
    job: RefCell<Option<Rc<Job>>>,
    /// Bound by the first inbound message; until then a scheduled digest has no chat.
    chat_id: RefCell<Option<String>>,
}

#[derive(Clone)]
pub struct DigestReporter(Rc<Inner>);

impl DigestReporter {
    pub fn new(deps: DigestReporterDeps) -> Self {
        let chat_id = RefCell::new(deps.chat_id.clone());
        DigestReporter(Rc::new(Inner {
            deps,
            job: RefCell::new(None),
            chat_id,
        }))
    }

    /// Binds the digest chat: the first binding stays, a configured chat is never replaced.
    pub fn set_chat_id(&self, id: &str) {
        let mut chat_id = self.0.chat_id.borrow_mut();
        if chat_id.is_none() {
            *chat_id = Some(id.to_owned());
        }
    }

    /// Schedules the digest; nothing when disabled or the expression is refused. A zone the
    /// system does not know is thrown from here.
    pub fn start(&self) -> Result<(), DaemonError> {
        let deps = &self.0.deps;
        if !deps.config.enabled {
            return Ok(());
        }
        let zone = [&deps.config.timezone, &deps.daemon_timezone]
            .into_iter()
            .find(|zone| !zone.is_empty());

        if let Err(error) = Cron::new(&deps.config.schedule, None) {
            let mut meta = Meta::new();
            meta.insert("schedule", deps.config.schedule.as_str());
            meta.insert(
                "error",
                error_value(error.name, error.message.as_str(), None, None, None),
            );
            deps.logger
                .error("Invalid digest cron schedule, digest disabled", Some(meta));
            return Ok(());
        }

        let job = Rc::new(Job {
            cron: Cron::new(&deps.config.schedule, zone.map(String::as_str))?,
            zoned: zone.is_some(),
            current_run: Cell::new(None),
            killed: Cell::new(false),
            timer: RefCell::new(None),
        });
        self.schedule(&job)?;
        *self.0.job.borrow_mut() = Some(job);
        Ok(())
    }

    /// `Cron.schedule()`.
    fn schedule(&self, job: &Rc<Job>) -> Result<(), DaemonError> {
        if job.killed.get() {
            return Ok(());
        }
        // `msToNext()`: from now to the occurrence after now.
        let now = date_now();
        let Some(next_from_now) = job.cron.next_run(now)? else {
            return Ok(());
        };
        let from = if job.zoned {
            (now / 1000.0).floor() * 1000.0
        } else {
            now
        };
        let delay = next_from_now - from;
        // `nextRun(currentRun)`: the occurrence the timer waits for.
        let Some(target) = job.cron.next_run(job.current_run.get().unwrap_or(now))? else {
            return Ok(());
        };
        if delay.is_nan() {
            return Ok(());
        }
        let reporter = self.clone();
        let armed = job.clone();
        let handle = set_timeout(delay.min(MAX_DELAY_MS), move || {
            reporter.check_trigger(&armed, target);
        });
        *job.timer.borrow_mut() = Some(handle);
        Ok(())
    }

    /// `Cron._checkTrigger(target)`.
    fn check_trigger(&self, job: &Rc<Job>, target: f64) {
        let now = date_now();
        if now >= target {
            job.current_run.set(Some(now));
            let sending = start(self.send_digest_task());
            // `() => { void this.sendDigest(); }`: a rejection is nobody's.
            detach(
                "digest",
                async move { sending.await.map(drop).map_err(Thrown) },
            );
        }
        if let Err(error) = self.schedule(job) {
            sb_rt::uncaught(Thrown(error.to_string()));
        }
    }

    fn send_digest_task(&self) -> impl Future<Output = Result<DigestDelivery, String>> + 'static {
        let reporter = self.clone();
        async move { reporter.send_digest().await.map_err(|e| e.to_string()) }
    }

    /// Sends a digest now, for the cron job and the command line. An undelivered digest leaves
    /// the delta baseline as it was, so that the next one covers the same window.
    pub async fn send_digest(&self) -> Result<DigestDelivery, DaemonError> {
        let deps = &self.0.deps;
        let now = date_now();
        let dashboard_url = self.dashboard_url();

        let snapshot = self.gather_snapshot(dashboard_url.clone());
        let deltas = self.calculate_deltas(&snapshot)?;
        let markdown = format_digest(&snapshot, &deltas);

        let mut truncated = false;
        let mut delivered = false;
        let mut reason = None;
        let chat_id = self.0.chat_id.borrow().clone().filter(|id| !id.is_empty());
        let sender = deps.channel_sender.clone();
        if let (Some(sender), Some(chat_id)) = (sender.clone(), chat_id) {
            let channel_type = deps.channel_type.as_deref().unwrap_or("web");
            let final_markdown = truncate_for_channel(&markdown, channel_type, &dashboard_url);
            truncated = final_markdown.len() < markdown.len();

            let sent: LocalFuture<'static, Result<(), AppError>> =
                Box::pin(
                    async move { sender.send_markdown(&chat_id, &final_markdown, None).await },
                );
            match start(sent).await {
                Ok(()) => delivered = true,
                Err(error) => {
                    let mut meta = Meta::new();
                    meta.insert(
                        "error",
                        error_value(
                            error.name.as_str(),
                            error.message.as_str(),
                            None,
                            None,
                            None,
                        ),
                    );
                    deps.logger.error("Failed to send digest", Some(meta));
                    reason = Some(format!("the chat send failed: {}", error.message));
                }
            }
        } else {
            deps.logger
                .warn("No channel available for digest delivery -- skipping", None);
            reason = Some(
                if sender.is_some() {
                    "no chat is bound yet (the digest goes to the first chat that messages Strada after it starts)"
                } else {
                    "no chat channel is configured"
                }
                .to_owned(),
            );
        }

        let channel_type = deps.channel_type.clone().unwrap_or_else(|| "none".into());
        if delivered {
            self.update_digest_state(&snapshot, now)?;
        } else {
            let mut meta = Meta::new();
            meta.insert("channelType", channel_type.as_str());
            meta.insert(
                "hasChatId",
                self.0
                    .chat_id
                    .borrow()
                    .as_deref()
                    .is_some_and(|id| !id.is_empty()),
            );
            deps.logger.warn(
                "Digest not delivered; delta baseline left unchanged so the next digest re-covers this window",
                Some(meta),
            );
        }

        deps.event_bus
            .emit(&DaemonEvent::DaemonDigestSent(DigestSentEvent {
                channel_type,
                section_count: count_sections(&snapshot),
                truncated,
                delivered,
                timestamp: now,
            }));

        Ok(DigestDelivery {
            markdown,
            delivered,
            reason,
        })
    }

    /// The digest `send_digest` would send now; nothing is sent and no state moves.
    pub fn preview_digest(&self) -> Result<JsString, DaemonError> {
        let snapshot = self.gather_snapshot(self.dashboard_url());
        let deltas = self.calculate_deltas(&snapshot)?;
        Ok(format_digest(&snapshot, &deltas))
    }

    pub fn stop(&self) {
        if let Some(job) = self.0.job.borrow_mut().take() {
            job.killed.set(true);
            if let Some(timer) = job.timer.borrow_mut().take() {
                timer.clear();
            }
        }
    }

    fn dashboard_url(&self) -> String {
        format!(
            "http://localhost:{}",
            number_to_string(self.0.deps.dashboard_port.unwrap_or(3100.0))
        )
    }

    fn gather_snapshot(&self, dashboard_url: String) -> DigestSnapshot {
        let deps = &self.0.deps;
        let mut snapshot = DigestSnapshot {
            dashboard_url,
            ..DigestSnapshot::default()
        };
        if let Some(Ok(aggregation)) = deps.metrics_storage.as_ref().map(|source| source()) {
            snapshot.tasks_completed = aggregation.success_count;
            snapshot.tasks_failed = aggregation.failure_count;
        }
        if let Some(Ok(stats)) = deps.learning_storage.as_ref().map(|source| source()) {
            snapshot.total_active_instincts = stats.active_instinct_count;
            snapshot.instincts_learned = stats.instinct_count;
        }
        if let Some(Ok(usage)) = deps.budget_tracker.as_ref().map(|source| source()) {
            snapshot.budget_used = Some(usage.used_usd);
            snapshot.budget_limit = usage.limit_usd;
        }
        // BEGIN W9-04: trigger, error, promotion and goal data are never gathered.
        let triggers: Vec<DigestTrigger> = Vec::new();
        let errors: Vec<DigestError> = Vec::new();
        snapshot.triggers = triggers;
        snapshot.errors = errors;
        snapshot.instincts_promoted = 0.0;
        snapshot.goal_progress = None;
        // END W9-04
        snapshot
    }

    fn state(&self, key: &str) -> Result<Option<String>, DaemonError> {
        Ok(self.0.deps.storage.get_daemon_state(key)?)
    }

    fn calculate_deltas(&self, snapshot: &DigestSnapshot) -> Result<DigestDeltas, DaemonError> {
        let last_timestamp = self.state("digest_last_timestamp")?;
        let last_tasks = self.state("digest_last_tasks_completed")?;
        let last_instincts = self.state("digest_last_active_instincts")?;
        let last_budget = self.state("digest_last_budget_used")?;

        let mut deltas = DigestDeltas::default();
        // BEGIN W9-04
        if let Some(at) = last_timestamp.filter(|at| !at.is_empty()) {
            deltas.last_digest_time = Some(to_number(&at));
        }
        // END W9-04
        if let Some(previous) = last_tasks {
            let previous = to_number(&previous);
            let current = snapshot.tasks_completed + snapshot.tasks_failed;
            if current > previous {
                deltas.task_delta = Some(current - previous);
            }
        }
        if let Some(previous) = last_instincts {
            let previous = to_number(&previous);
            if snapshot.total_active_instincts > previous {
                deltas.instinct_delta = Some(snapshot.total_active_instincts - previous);
            }
        }
        if let (Some(previous), Some(used)) = (last_budget, snapshot.budget_used) {
            let previous = to_number(&previous);
            if used > previous {
                deltas.budget_delta =
                    Some(to_number(&to_fixed(used - previous, 2).unwrap_or_default()));
            }
        }
        Ok(deltas)
    }

    fn update_digest_state(
        &self,
        snapshot: &DigestSnapshot,
        timestamp: f64,
    ) -> Result<(), DaemonError> {
        let storage = &self.0.deps.storage;
        storage.set_daemon_state("digest_last_timestamp", &number_to_string(timestamp))?;
        storage.set_daemon_state(
            "digest_last_tasks_completed",
            &number_to_string(snapshot.tasks_completed + snapshot.tasks_failed),
        )?;
        storage.set_daemon_state(
            "digest_last_active_instincts",
            &number_to_string(snapshot.total_active_instincts),
        )?;
        if let Some(used) = snapshot.budget_used {
            storage.set_daemon_state("digest_last_budget_used", &number_to_string(used))?;
        }
        Ok(())
    }
}

fn count_sections(snapshot: &DigestSnapshot) -> f64 {
    let mut sections = [
        snapshot.tasks_completed > 0.0 || snapshot.tasks_failed > 0.0,
        snapshot.instincts_learned > 0.0
            || snapshot.instincts_promoted > 0.0
            || snapshot.total_active_instincts > 0.0,
        snapshot.budget_used.is_some(),
    ]
    .iter()
    .filter(|present| **present)
    .count();
    // BEGIN W9-04
    sections += usize::from(!snapshot.errors.is_empty());
    sections += usize::from(!snapshot.triggers.is_empty());
    sections += usize::from(snapshot.goal_progress.is_some());
    // END W9-04
    sections as f64
}
