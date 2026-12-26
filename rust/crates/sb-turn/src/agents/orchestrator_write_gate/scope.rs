//! Whose work a run is: the `AsyncLocalStorage` of the chat run and the lineage kept for it.

use std::future::Future;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_records::tasks::chat_work_store::Lineage;
use sb_rt::{Task, ambient_of, start, with_ambient};

use super::{ChatWork, ChatWriteHost};

#[derive(Default)]
pub(super) struct ChatScope {
    pub(super) task_id: Option<String>,
    pub(super) host: Option<ChatWriteHost>,
    pub(super) chat_id: Option<String>,
    pub(super) identity_key: Option<String>,
    /// The task whose lineage an interactive rerun belongs to.
    pub(super) continuing: Option<String>,
    /// The lineage of a run answering a message on the spot: it has no task row.
    pub(super) interactive: Option<Rc<Lineage>>,
}

pub(super) fn scope() -> Option<Rc<ChatScope>> {
    ambient_of::<ChatScope>()
}

pub(super) fn records(error: impl std::fmt::Display) -> AppError {
    AppError::new(error.to_string())
}

/// The task a run belongs to: a supervisor node runs as `<task id>:<node id>`.
pub(super) fn task_of_run(run_id: &str) -> &str {
    run_id.split(':').next().unwrap_or(run_id)
}

/// The id an interactive run's lineage is kept under.
pub(super) fn lineage_of_run(run_id: &str) -> String {
    format!("run:{run_id}")
}

pub struct ChatWorkContext {
    pub chat_id: String,
    pub user_id: Option<String>,
    pub task_run_id: Option<String>,
    pub identity_key: Option<String>,
    /// The run is a person's message being answered on the spot (`handleMessage`).
    pub answering: bool,
}

/// Runs `run` as part of this run's task. A run that is no task of its own (a delegated
/// sub-agent) stays part of the work that started it. What `run` does before its first wait is
/// done at this call.
///
/// # Errors
///
/// What the chat work store threw, before `run` is called.
pub fn with_chat_work<T, F>(
    chat_work: &ChatWork,
    host: ChatWriteHost,
    context: ChatWorkContext,
    run: impl FnOnce() -> F + 'static,
) -> Result<Task<T>, AppError>
where
    T: Clone + 'static,
    F: Future<Output = T> + 'static,
{
    let outer = scope();
    let task_id = context
        .task_run_id
        .as_deref()
        .map(|run_id| task_of_run(run_id).to_owned());
    if outer.as_ref().is_some_and(|o| o.host.is_some()) {
        let own_task = match task_id.as_deref() {
            Some(task_id) => chat_work()?.is_task(task_id).map_err(records)?,
            None => false,
        };
        if !own_task {
            return Ok(start(async move { run().await }));
        }
    }
    let continuing = outer.as_ref().and_then(|o| o.continuing.clone());
    // Known from the start, not from the calls' mode: loop recovery delegates in "background"
    // mode inside such a run. A rerun keeps the lineage it repeats.
    let answered = if context.answering {
        continuing.clone().or_else(|| context.task_run_id.clone())
    } else {
        None
    };
    let interactive = match answered {
        None => None,
        Some(answered) => Some(Rc::new(
            chat_work()?
                .lineage_of(&answered)
                .map_err(records)?
                .unwrap_or_else(|| Lineage {
                    root: lineage_of_run(&answered),
                    sender: context.user_id.clone().unwrap_or_default(),
                }),
        )),
    };
    let scope = ChatScope {
        task_id,
        host: Some(host),
        chat_id: Some(context.chat_id),
        identity_key: context.identity_key,
        continuing,
        interactive,
    };
    Ok(start(with_ambient(scope, async move { run().await })))
}

/// A rerun of a task's request that is no task itself (`/retry`, a checkpoint resume).
pub fn in_chat_lineage<T, F>(task_id: &str, run: impl FnOnce() -> F + 'static) -> Task<T>
where
    T: Clone + 'static,
    F: Future<Output = T> + 'static,
{
    let scope = ChatScope {
        continuing: Some(task_of_run(task_id).to_owned()),
        ..ChatScope::default()
    };
    start(with_ambient(scope, async move { run().await }))
}

/// A task that takes over a run's work shares its lineage: retries, the goal hand-off.
///
/// # Errors
///
/// What the chat work store threw.
pub fn inherit_write_hold(
    chat_work: &ChatWork,
    from_run_id: Option<&str>,
    to_task_id: &str,
) -> Result<(), AppError> {
    let Some(from_run_id) = from_run_id else {
        return Ok(());
    };
    let store = chat_work()?;
    // A run answering a message (a /retry rerun among them) has a run id no task row carries:
    // its scope knows the lineage, the id does not.
    let lineage = match scope().and_then(|s| s.interactive.clone()) {
        Some(lineage) => Some((*lineage).clone()),
        None => store
            .lineage_of(task_of_run(from_run_id))
            .map_err(records)?,
    };
    if let Some(lineage) = lineage {
        store.join(to_task_id, &lineage).map_err(records)?;
    }
    Ok(())
}

/// Records that a person sent the chat request a task runs. A campaign's and a daemon's tasks
/// never are, also when a person resumes one. The arguments are the task's own fields.
///
/// # Errors
///
/// What the chat work store threw.
pub fn note_waiting_person(
    chat_work: &ChatWork,
    task_id: &str,
    origin: Option<&str>,
    campaign_id: Option<&str>,
    asker: Option<&str>,
) -> Result<(), AppError> {
    if campaign_id.is_none_or(str::is_empty) && origin != Some("daemon") {
        chat_work()?
            .note(task_id, asker.unwrap_or_default())
            .map_err(records)?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitingPerson {
    pub user_id: Option<String>,
}

/// Who sent the request this run works on, if a person did.
///
/// # Errors
///
/// What the chat work store threw.
pub fn waiting_person_of(
    chat_work: &ChatWork,
    task_run_id: Option<&str>,
) -> Result<Option<WaitingPerson>, AppError> {
    let Some(task_run_id) = task_run_id else {
        return Ok(None);
    };
    let lineage = chat_work()?
        .lineage_of(task_of_run(task_run_id))
        .map_err(records)?;
    Ok(lineage.map(|lineage| WaitingPerson {
        user_id: Some(lineage.sender).filter(|s| !s.is_empty()),
    }))
}
