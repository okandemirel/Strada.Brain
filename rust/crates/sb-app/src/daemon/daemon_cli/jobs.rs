//! The changes that can outlast one HTTP answer (`memory:consolidate`, `deploy:check`): the
//! runtime answers 202 `{ jobId }` at once and the shell polls `GET /api/daemon/jobs/:id`.

use std::rc::Rc;

use sb_instance::core::daemon_dashboard_client::{DaemonOperatorClient, DashboardReadResult};
use sb_js::json::{Object, Value};
use sb_js::zod::Schema;
use sb_rt::{AbortController, AbortReason, AbortSignal, Task, date_now, set_timeout, start};

use super::DaemonCliDeps;
use super::client::operator_client_for;
use super::render::format_duration;
use super::wire;
use crate::command_io::{Io, Thrown};

/// A stream the one-line progress indicator is written to (stderr by default).
pub trait ProgressStream {
    fn is_tty(&self) -> bool;
    fn write(&self, text: &str);
}

/// What stops the waiting (not the job).
pub struct Interrupt {
    pub signal: AbortSignal,
    pub dispose: Box<dyn FnOnce()>,
}

/// How a shell waits on a job the runtime runs.
#[derive(Default)]
pub struct JobWaitOptions {
    /// Between two looks at the job.
    pub poll_interval_ms: Option<f64>,
    /// Ctrl-C by default.
    pub interrupt: Option<Rc<dyn Fn() -> Interrupt>>,
    pub progress: Option<Rc<dyn ProgressStream>>,
}

const JOB_POLL_INTERVAL_MS: f64 = 1_500.0;
/// Consecutive unanswered looks before the shell stops waiting and says so.
const JOB_POLL_MISSES: u32 = 3;

/// The first Ctrl-C stops the waiting; the next one ends the process, as it does once the wait
/// is over.
fn interrupt_on_sigint() -> Interrupt {
    let controller = AbortController::new();
    let signal = controller.signal().clone();
    listen_once(controller);
    Interrupt {
        signal,
        dispose: Box::new(default_sigint),
    }
}

#[cfg(unix)]
fn listen_once(controller: AbortController) {
    use tokio::signal::unix::{SignalKind, signal};
    let Ok(mut interrupts) = signal(SignalKind::interrupt()) else {
        return;
    };
    drop(start(async move {
        if interrupts.recv().await.is_some() {
            default_sigint();
            controller.abort(AbortReason::Aborted);
        }
    }));
}

#[cfg(windows)]
fn listen_once(controller: AbortController) {
    drop(start(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            controller.abort(AbortReason::Aborted);
        }
    }));
}

/// The handler stays installed once a listener was: put the default action back.
fn default_sigint() {
    #[cfg(unix)]
    // SAFETY: sets the disposition of one signal to its default; no handler of ours runs.
    #[allow(unsafe_code)]
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_DFL);
    }
}

/// Resolves true after `ms`, or false as soon as `signal` aborts.
fn pause(ms: f64, signal: &AbortSignal) -> Task<bool> {
    let waited = Task::pending();
    if signal.aborted() {
        waited.settle(false);
        return waited;
    }
    let on_time = waited.clone();
    let listener = Rc::new(std::cell::Cell::new(None));
    let (at_time, aborted_signal) = (listener.clone(), signal.clone());
    let timer = set_timeout(ms, move || {
        if let Some(id) = at_time.take() {
            aborted_signal.remove_listener(id);
        }
        on_time.settle(true);
    });
    let on_abort = waited.clone();
    listener.set(Some(signal.add_listener(move |_| {
        timer.clear();
        on_abort.settle(false);
        Ok(())
    })));
    waited
}

/// Where the indicator goes.
enum Progress {
    Given(Rc<dyn ProgressStream>),
    Stderr(bool),
}

/// Rewritten in place on a terminal; on a pipe or a log, one line when the wait starts.
struct JobProgress {
    stream: Progress,
    job_id: String,
    started_at: f64,
    frame: usize,
    shown: bool,
}

impl JobProgress {
    fn new(stream: Progress, job_id: &str, io: &mut Io<'_, '_>) -> Self {
        let mut progress = JobProgress {
            stream,
            job_id: job_id.to_owned(),
            started_at: date_now(),
            frame: 0,
            shown: false,
        };
        if progress.is_tty() {
            progress.tick(io);
        } else {
            progress.write(
                &format!(
                    "Waiting for job {job_id} in the running Strada (Ctrl-C stops waiting, not the job)...\n"
                ),
                io,
            );
        }
        progress
    }

    fn is_tty(&self) -> bool {
        match &self.stream {
            Progress::Given(stream) => stream.is_tty(),
            Progress::Stderr(tty) => *tty,
        }
    }

    fn write(&self, text: &str, io: &mut Io<'_, '_>) {
        match &self.stream {
            Progress::Given(stream) => stream.write(text),
            Progress::Stderr(_) => io.write_err(text),
        }
    }

    fn tick(&mut self, io: &mut Io<'_, '_>) {
        if !self.is_tty() {
            return;
        }
        const FRAMES: [char; 4] = ['|', '/', '-', '\\'];
        let elapsed = format_duration(date_now() - self.started_at);
        let frame = FRAMES[self.frame % FRAMES.len()];
        self.frame += 1;
        self.write(
            &format!(
                "\r{frame} Waiting for job {} ({elapsed}; Ctrl-C stops waiting, not the job)\x1b[K",
                self.job_id
            ),
            io,
        );
        self.shown = true;
    }

    fn clear(&mut self, io: &mut Io<'_, '_>) {
        if self.shown {
            self.write("\r\x1b[K", io);
        }
        self.shown = false;
    }
}

/// Starts a long change as a job in the running runtime and waits for its result. An answer that
/// is not a job start is the result itself.
#[allow(clippy::too_many_arguments)]
pub async fn run_remote_job(
    what: &str,
    path: &str,
    body: Object,
    result_schema: Schema,
    deps: &DaemonCliDeps,
    tty: bool,
    io: &mut Io<'_, '_>,
) -> Result<Option<Value>, Thrown> {
    let Some(client) = operator_client_for(what, deps, io).await else {
        return Ok(None);
    };
    let posted = client.post_json(path, &body, None).map_err(|e| e.message)?;
    let body = match posted.await {
        DashboardReadResult::Ok { body } => body,
        DashboardReadResult::Unreachable { message } => {
            io.fail(&format!("Cannot {what}: {message}"));
            return Ok(None);
        }
        DashboardReadResult::Refused {
            status,
            message,
            body,
        } => {
            io.fail(&format!("Cannot {what}: {}", message.to_string_lossy()));
            if status == 409.0
                && let Some(body) = body
                && let Ok(running) = wire::job_started().safe_parse(body)
            {
                let id = wire::text(&running, "jobId");
                io.error(&format!("Follow that job with `strada daemon job {id}`."));
            }
            return Ok(None);
        }
    };
    let job = wire::job_started().safe_parse(body.clone());
    let Ok(job) = job else {
        if let Ok(immediate) = result_schema.safe_parse(body) {
            return Ok(Some(immediate));
        }
        io.fail(&format!(
            "Cannot {what}: the dashboard at {} answered POST {path} in an unexpected shape.",
            client.base_url
        ));
        return Ok(None);
    };
    let job_id = wire::text(&job, "jobId");
    Ok(wait_for_job(what, &client, &job_id, result_schema, deps, tty, io).await)
}

/// Polls a job until it settles; Ctrl-C stops the waiting, never the job.
async fn wait_for_job(
    what: &str,
    client: &DaemonOperatorClient,
    job_id: &str,
    result_schema: Schema,
    deps: &DaemonCliDeps,
    tty: bool,
    io: &mut Io<'_, '_>,
) -> Option<Value> {
    let wait = &deps.job_wait;
    let interrupt = wait
        .interrupt
        .as_ref()
        .map_or_else(interrupt_on_sigint, |interrupt| interrupt());
    let stream = wait
        .progress
        .clone()
        .map_or(Progress::Stderr(tty), Progress::Given);
    let mut progress = JobProgress::new(stream, job_id, io);
    let result = poll(
        what,
        client,
        job_id,
        result_schema,
        wait.poll_interval_ms.unwrap_or(JOB_POLL_INTERVAL_MS),
        &interrupt.signal,
        &mut progress,
        io,
    )
    .await;
    (interrupt.dispose)();
    result
}

#[allow(clippy::too_many_arguments)]
async fn poll(
    what: &str,
    client: &DaemonOperatorClient,
    job_id: &str,
    result_schema: Schema,
    interval: f64,
    signal: &AbortSignal,
    progress: &mut JobProgress,
    io: &mut Io<'_, '_>,
) -> Option<Value> {
    let look_later =
        format!("It may still be running; look at it with `strada daemon job {job_id}`.");
    let fail = |progress: &mut JobProgress, io: &mut Io<'_, '_>, lines: &[&str]| {
        progress.clear(io);
        for line in lines {
            io.fail(line);
        }
        None
    };
    let mut misses = 0;
    loop {
        if !pause(interval, signal).await {
            progress.clear(io);
            io.error(&format!(
                "Stopped waiting. Job {job_id} keeps running in Strada; see how it ends with `strada daemon job {job_id}`."
            ));
            io.exit_code = 130;
            return None;
        }
        let read = client.get_json(&format!("/api/daemon/jobs/{job_id}")).await;
        if matches!(read, DashboardReadResult::Unreachable { .. }) {
            misses += 1;
            if misses < JOB_POLL_MISSES {
                continue;
            }
        }
        let body = match read {
            DashboardReadResult::Ok { body } => body,
            DashboardReadResult::Unreachable { message } => {
                let line = format!("Cannot follow job {job_id} ({what}): {message}");
                return fail(progress, io, &[&line, &look_later]);
            }
            DashboardReadResult::Refused { message, .. } => {
                let line = format!(
                    "Cannot follow job {job_id} ({what}): {}",
                    message.to_string_lossy()
                );
                return fail(progress, io, &[&line, &look_later]);
            }
        };
        misses = 0;
        let Ok(job) = wire::job().safe_parse(body) else {
            let line = format!(
                "Cannot follow job {job_id} ({what}): the dashboard at {} answered in an unexpected shape.",
                client.base_url
            );
            return fail(progress, io, &[&line, &look_later]);
        };
        match wire::text(&job, "state").as_str() {
            "running" => {
                progress.tick(io);
                continue;
            }
            "failed" => {
                let why =
                    wire::maybe_text(&job, "error").unwrap_or_else(|| "no reason given".to_owned());
                let line = format!("Cannot {what}: it failed in the running Strada: {why}");
                return fail(progress, io, &[&line]);
            }
            _ => {}
        }
        let result = job.get("result").cloned().unwrap_or(Value::Undefined);
        let Ok(result) = result_schema.safe_parse(result) else {
            let line = format!(
                "Cannot {what}: job {job_id} finished with a result in an unexpected shape."
            );
            return fail(progress, io, &[&line]);
        };
        progress.clear(io);
        return Some(result);
    }
}
