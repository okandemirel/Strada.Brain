//! `agents/tools/regex-line-matcher.ts`: line-by-line regex matching on a thread of its own,
//! under a time limit.
//!
//! grep_search runs a regex the MODEL wrote, and a pattern with nested quantifiers backtracks
//! for hours. The original runs it on a worker and terminates the worker. A thread cannot be
//! terminated, so this one is handed a flag that ends the engine's search.

use std::cell::RefCell;
use std::future::ready;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use sb_js::jsre::{RegExp, set_thread_interrupt};
use sb_rt::{Task, race, set_timeout, start};
use tokio::sync::oneshot;

use crate::error::Error;

/// The lines that matched, and how many there were.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineMatchResult {
    /// (zero-based line index, line text) for each matching line, in order.
    pub hits: Vec<(usize, String)>,
    /// Number of lines the text split into.
    pub line_count: usize,
}

type Answer = Result<LineMatchResult, String>;

struct Job {
    text: String,
    limit: usize,
    answer: oneshot::Sender<Answer>,
}

struct Worker {
    jobs: mpsc::Sender<Job>,
    stop: Arc<AtomicBool>,
}

#[derive(Clone)]
enum Outcome {
    Answered(Answer),
    TimedOut,
}

pub struct WorkerLineMatcher {
    source: Vec<u16>,
    flags: String,
    timeout_ms: f64,
    worker: RefCell<Option<Worker>>,
}

fn matched(regex: &mut RegExp, text: &str, limit: usize) -> Answer {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut hits = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if hits.len() >= limit {
            break;
        }
        let units: Vec<u16> = line.encode_utf16().collect();
        regex.last_index = 0;
        if regex.try_test(&units).map_err(|e| e.to_string())? {
            hits.push((i, (*line).to_owned()));
        }
    }
    Ok(LineMatchResult {
        hits,
        line_count: lines.len(),
    })
}

fn serve(source: &[u16], flags: &str, jobs: &mpsc::Receiver<Job>, stop: Arc<AtomicBool>) {
    set_thread_interrupt(Some(Arc::clone(&stop)));
    let mut regex = RegExp::new(source, flags).map_err(|e| e.to_string());
    for job in jobs {
        let answer = match &mut regex {
            Ok(regex) => matched(regex, &job.text, job.limit),
            Err(why) => Err(why.clone()),
        };
        if stop.load(Ordering::Relaxed) {
            break;
        }
        // Nobody may be waiting any more.
        let _ = job.answer.send(answer);
    }
}

impl WorkerLineMatcher {
    /// `source` and `flags` are already validated by the caller; `timeout_ms` is the budget for
    /// one [`Self::find`] call.
    pub fn new(source: Vec<u16>, flags: &str, timeout_ms: f64) -> Self {
        Self {
            source,
            flags: flags.to_owned(),
            timeout_ms,
            worker: RefCell::new(None),
        }
    }

    fn jobs(&self) -> Result<mpsc::Sender<Job>, Error> {
        if let Some(worker) = self.worker.borrow().as_ref() {
            return Ok(worker.jobs.clone());
        }
        let (jobs, queue) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (source, flags, flag) = (self.source.clone(), self.flags.clone(), Arc::clone(&stop));
        std::thread::Builder::new()
            .name("sb-grep".to_owned())
            .spawn(move || serve(&source, &flags, &queue, flag))
            .map_err(|e| Error::RegexWorker(e.to_string()))?;
        *self.worker.borrow_mut() = Some(Worker {
            jobs: jobs.clone(),
            stop,
        });
        Ok(jobs)
    }

    /// `match()`: tests each line of `text` (split on "\n") from its start, stopping after
    /// `limit` hits.
    pub async fn find(&self, text: String, limit: usize) -> Result<LineMatchResult, Error> {
        let jobs = ready(self.jobs()).await?;
        let (answer, waiting) = oneshot::channel();
        let exited = || Err("regex worker exited (code 1)".to_owned());
        if jobs
            .send(Job {
                text,
                limit,
                answer,
            })
            .is_err()
        {
            return Err(Error::RegexWorker(
                "regex worker exited (code 1)".to_owned(),
            ));
        }
        let timed_out: Task<Outcome> = Task::pending();
        let late = timed_out.clone();
        let timer = set_timeout(self.timeout_ms, move || late.settle(Outcome::TimedOut));
        let answered =
            start(async move { Outcome::Answered(waiting.await.unwrap_or_else(|_| exited())) });
        let first = race(vec![answered, timed_out]).await;
        timer.clear();
        match first.value {
            Outcome::Answered(Ok(found)) => Ok(found),
            Outcome::Answered(Err(why)) => {
                self.stop();
                Err(Error::RegexWorker(why))
            }
            Outcome::TimedOut => {
                self.stop();
                Err(Error::RegexTimeout(self.timeout_ms))
            }
        }
    }

    fn stop(&self) {
        if let Some(worker) = self.worker.borrow_mut().take() {
            worker.stop.store(true, Ordering::Relaxed);
        }
    }

    /// Stops the thread, if one is running. Safe to call more than once.
    pub async fn close(&self) {
        self.stop();
        ready(()).await;
    }
}

impl Drop for WorkerLineMatcher {
    fn drop(&mut self) {
        self.stop();
    }
}
