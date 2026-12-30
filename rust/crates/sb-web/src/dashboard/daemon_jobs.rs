//! `dashboard/daemon-jobs.ts`: long daemon operations as jobs. In memory, one dashboard's:
//! at most one running job per kind, finished jobs kept for an hour, and the table bounded.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::LocalFuture;
use sb_js::json::{Object, Value};
use sb_rt::{date_now, detach, start};

/// `DAEMON_JOB_KINDS`.
pub const DAEMON_JOB_KINDS: [&str; 2] = ["memory:consolidate", "deploy:check"];
pub const DEFAULT_MAX_JOBS: f64 = 50.0;
pub const DEFAULT_JOB_RETAIN_MS: f64 = 60.0 * 60_000.0;

/// What a job runs: its result, or the message of what it threw.
pub type JobRun = LocalFuture<'static, Result<Value, String>>;

/// One job as GET /api/daemon/jobs/:id answers it, and what a start answered.
#[derive(Clone, Debug, PartialEq)]
pub enum DaemonJobStart {
    Started(DaemonJobView),
    /// One of this kind is still running: that one, not a second.
    Busy(DaemonJobView),
}

#[derive(Clone, Debug, PartialEq)]
pub struct DaemonJobView {
    pub id: String,
    pub kind: &'static str,
    /// "running", "done" or "failed".
    pub state: &'static str,
    pub started_at: f64,
    pub finished_at: Option<f64>,
    pub result: Value,
    pub error: Option<String>,
}

impl DaemonJobView {
    pub fn to_value(&self) -> Value {
        let mut out = Object::new();
        out.insert("id", self.id.clone());
        out.insert("kind", self.kind);
        out.insert("state", self.state);
        out.insert("startedAt", self.started_at);
        if let Some(finished_at) = self.finished_at {
            out.insert("finishedAt", finished_at);
        }
        if self.state == "done" && self.result != Value::Undefined {
            out.insert("result", self.result.clone());
        }
        if let Some(error) = &self.error {
            out.insert("error", error.clone());
        }
        Value::Object(out)
    }
}

/// `DaemonJobRegistryOptions`.
#[derive(Default)]
pub struct DaemonJobOptions {
    pub max_jobs: Option<f64>,
    pub retain_ms: Option<f64>,
    pub now: Option<Rc<dyn Fn() -> f64>>,
}

/// Insertion order is start order: the first finished entry is the oldest.
type Jobs = Rc<RefCell<LinkedHashMap<String, DaemonJobView>>>;

pub struct DaemonJobRegistry {
    jobs: Jobs,
    max_jobs: f64,
    retain_ms: f64,
    now: Rc<dyn Fn() -> f64>,
}

impl Default for DaemonJobRegistry {
    fn default() -> Self {
        Self::new(DaemonJobOptions::default())
    }
}

/// `randomUUID()`.
fn random_uuid() -> String {
    let mut bytes = [0_u8; 16];
    // Without a random source Node does not start.
    #[allow(clippy::expect_used)]
    getrandom::fill(&mut bytes).expect("the system gives no random bytes");
    sb_js::uuid_v4(bytes)
}

impl DaemonJobRegistry {
    pub fn new(options: DaemonJobOptions) -> Self {
        Self {
            jobs: Jobs::default(),
            max_jobs: options.max_jobs.unwrap_or(DEFAULT_MAX_JOBS).max(1.0),
            retain_ms: options.retain_ms.unwrap_or(DEFAULT_JOB_RETAIN_MS),
            now: options.now.unwrap_or_else(|| Rc::new(date_now)),
        }
    }

    /// Starts `run` as the `kind` job unless one is already running. `run` is called before
    /// this returns; its outcome is kept on the job.
    pub fn start(&self, kind: &'static str, run: impl FnOnce() -> JobRun) -> DaemonJobStart {
        self.prune();
        let running = self
            .jobs
            .borrow()
            .values()
            .find(|job| job.kind == kind && job.state == "running")
            .cloned();
        if let Some(job) = running {
            return DaemonJobStart::Busy(job);
        }
        self.make_room();

        let job = DaemonJobView {
            id: random_uuid(),
            kind,
            state: "running",
            started_at: (self.now)(),
            finished_at: None,
            result: Value::Undefined,
            error: None,
        };
        let id = job.id.clone();
        self.jobs.borrow_mut().insert(id.clone(), job.clone());
        let pending = start(run());
        let (jobs, now) = (self.jobs.clone(), self.now.clone());
        detach("daemon job", async move {
            // A settled promise's `then` runs a tick later.
            sb_rt::yield_now().await;
            let outcome = pending.await;
            if let Some(job) = jobs.borrow_mut().get_mut(&id) {
                match outcome {
                    Ok(result) => {
                        job.state = "done";
                        job.result = result;
                    }
                    Err(error) => {
                        job.state = "failed";
                        job.error = Some(error);
                    }
                }
                job.finished_at = Some(now());
            }
            Ok(())
        });
        DaemonJobStart::Started(job)
    }

    /// The job, or `None` when it never existed here or has expired.
    pub fn get(&self, id: &str) -> Option<DaemonJobView> {
        self.prune();
        self.jobs.borrow().get(id).cloned()
    }

    /// Forgets finished jobs older than the retention window.
    fn prune(&self) {
        let cutoff = (self.now)() - self.retain_ms;
        self.jobs
            .borrow_mut()
            .retain(|_, job| job.finished_at.is_none_or(|at| at > cutoff));
    }

    /// Drops the oldest finished jobs until one more fits. Running jobs are never dropped.
    fn make_room(&self) {
        let mut jobs = self.jobs.borrow_mut();
        let finished: Vec<String> = jobs
            .iter()
            .filter(|(_, job)| job.state != "running")
            .map(|(id, _)| id.clone())
            .collect();
        for id in finished {
            if (jobs.len() as f64) < self.max_jobs {
                return;
            }
            jobs.remove(&id);
        }
    }
}
