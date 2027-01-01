//! The gate: judges a write of work a person asked for in a chat, and asks them when it has to.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::JsError;
use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};
use sb_memory::memory::unified::user_profile_store::resolve_autonomous_mode_with_default;
use sb_records::tasks::chat_work_store::{ChatWorkStore, ClosedState};
use sb_rt::common::asking_a_person::while_asking_a_person;
use sb_rt::{AbortSignal, Owned, Task, set_immediate, start, yield_now};
use sb_security::security::dm_policy::DMPolicy;
use sb_verify::agents::autonomy::batch_write_gate::{BatchOperation, BatchParse};
use sb_verify::agents::write_judge::{
    BULK_CHANGED_FILES, BULK_DELETED_FILES, FindingKind, JudgeContext, Judged, Ledger, Operation,
    TrustKind, Verdict, VerdictKind, against_totals, judge_write, owned_content, rule_on,
};

use super::ChatWriteHost;
use super::confirmation::{ConfirmationWait, WriteConfirmationOutcome, request_write_confirmation};
use super::scope::{lineage_of_run, records, scope};

const REFUSED: &str = "Operation cancelled by user.";
/// Tell the model the truth: an unreachable confirmer is not a human refusal.
const UNAVAILABLE: &str = "Confirmation unavailable: no interactive user could be reached to approve this operation. It was NOT rejected — ask again when a user is present, or proceed another way.";

/// `DMPolicy.isAutonomousActive`.
pub trait AutonomyPolicy {
    fn is_autonomous_active(&self, chat_id: &str, user_id: Option<&str>) -> bool;
}

impl AutonomyPolicy for DMPolicy {
    fn is_autonomous_active(&self, chat_id: &str, user_id: Option<&str>) -> bool {
        DMPolicy::is_autonomous_active(self, chat_id, user_id)
    }
}

pub struct ChatWriteCall {
    pub mode: String,
    pub chat_id: String,
    pub user_id: Option<String>,
    pub run_id: Option<String>,
    /// `tool.metadata.category` of the tool about to run.
    pub tool_category: Option<String>,
    pub tool_name: String,
    pub input: Value,
    /// The steps of a batch or a chain; `None` for a tool that runs only itself.
    pub dispatched: Option<BatchParse>,
    /// Whether a step writes: a read named in a batch or chain is not judged.
    pub is_write: Rc<dyn Fn(&str) -> bool>,
    pub signal: Option<AbortSignal>,
    /// Where this run writes: its lease, or the project.
    pub project_path: String,
    pub host: ChatWriteHost,
}

/// `ran(ok)`, to be called once the tool has run.
pub type Ran = Rc<dyn Fn(bool) -> LocalFuture<'static, Result<(), AppError>>>;

#[derive(Clone, Default)]
pub struct ChatWriteRuling {
    /// Set when the call must not run: what the model is told.
    pub refusal: Option<&'static str>,
    pub ran: Option<Ran>,
}

impl ChatWriteRuling {
    fn refused(refusal: &'static str) -> Self {
        Self {
            refusal: Some(refusal),
            ran: None,
        }
    }
}

type Ruled = Result<ChatWriteRuling, AppError>;

thread_local! {
    /// The questions of one lineage, one at a time: nodes and sub-agents run side by side.
    static QUESTIONS: RefCell<HashMap<String, (u64, Task<Ruled>)>> = RefCell::default();
    static NEXT_QUESTION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// What a new process starts with: no question of this one holds another's back. The counter
/// stays, as a question left open takes its own entry out by its number.
#[cfg(any(test, feature = "test-hooks"))]
pub fn forget_questions() {
    QUESTIONS.with_borrow_mut(HashMap::clear);
}

async fn one_at_a_time(root: String, work: impl Future<Output = Ruled> + 'static) -> Ruled {
    let previous = QUESTIONS.with_borrow(|q| q.get(&root).map(|(_, task)| task.clone()));
    let id = NEXT_QUESTION.with(|next| {
        next.set(next.get() + 1);
        next.get()
    });
    let mine = start(async move {
        match previous {
            Some(previous) => {
                // `then(work, work)`: whether the one ahead succeeded or not.
                let _ = previous.await;
            }
            None => yield_now().await,
        }
        // `then` adopts the promise `work` returns.
        let pending = start(work);
        yield_now().await;
        pending.await
    });
    QUESTIONS.with_borrow_mut(|q| q.insert(root.clone(), (id, mine.clone())));
    let ruled = mine.await;
    QUESTIONS.with_borrow_mut(|q| {
        if q.get(&root).is_some_and(|(latest, _)| *latest == id) {
            q.remove(&root);
        }
    });
    ruled
}

fn range_error(error: JsError) -> AppError {
    let mut out = AppError::new(error.message);
    out.name = format!("{:?}", error.kind);
    out
}

fn is_large_change(ledger: &Ledger) -> bool {
    ledger.windows > 0
        || ledger
            .trusted
            .iter()
            .any(|(kind, _)| *kind == TrustKind::LargeChange)
}

/// `[...new Set([...have, ...more])]`.
fn unite(have: &mut Vec<String>, more: &[String]) {
    let mut seen = std::collections::HashSet::new();
    let mut all = std::mem::take(have);
    all.extend_from_slice(more);
    all.retain(|name| seen.insert(name.clone()));
    *have = all;
}

/// What the ruling of one call is made of, shared by both passes.
struct Gate {
    store: Rc<ChatWorkStore>,
    root: String,
    project: String,
    person: String,
    chat_id: String,
    tool_name: String,
    /// `task && taskId`: the task whose uses are held until it ends.
    used_by: Option<String>,
    operations: Vec<Operation>,
    context: JudgeContext,
}

impl Gate {
    async fn judge(&self) -> Result<Judged, AppError> {
        let ledger = self.store.read(&self.root).map_err(records)?.ledger;
        let judged = start(judge_write(
            self.operations.clone(),
            self.context.clone(),
            Owned::new(ledger),
        ));
        // The judge reads the file system: in Node it never settles within the microtasks that
        // are queued, so what they end (the question ahead of this one) ends first. The port's
        // file calls are ready at once.
        set_immediate().await;
        judged.await.map_err(range_error)
    }

    /// No wait between this and `approve`: what is ruled on is what gets booked.
    fn rule(&self, seen: Judged) -> Result<(Judged, Verdict), AppError> {
        let state = self.store.read(&self.root).map_err(records)?;
        let judged = against_totals(seen, &state.ledger);
        let failed = RefCell::new(None);
        let verdict = rule_on(
            &judged,
            state.closed.as_deref(),
            &state.ledger,
            |kind| match self.store.streak(&self.project, &self.person, kind) {
                Ok(streak) => streak as usize,
                Err(error) => {
                    failed.borrow_mut().get_or_insert_with(|| records(error));
                    0
                }
            },
        );
        if let Some(error) = failed.into_inner() {
            return Err(error);
        }
        let mut meta = Meta::new();
        meta.insert("chatId", self.chat_id.as_str());
        meta.insert("tool", self.tool_name.as_str());
        meta.insert("verdict", verdict.verdict.as_str());
        meta.insert("reason", verdict.reason.as_str());
        get_logger_safe()
            .info("Write of a chat request judged", Some(meta))
            .map_err(range_error)?;
        Ok((judged, verdict))
    }

    /// Books an approved call, so later ones are judged against it.
    fn approve(&self, judged: Judged, verdict: &Verdict, windows: usize) -> Ruled {
        // A large change, once a yes or trust let it through, is every file the task changes.
        let mut before = false;
        let mut after = false;
        let mut changed = Vec::new();
        self.store
            .update(&self.root, |ledger| {
                before = is_large_change(ledger);
                unite(&mut ledger.changed, &judged.changed);
                unite(&mut ledger.deleted, &judged.deleted);
                unite(&mut ledger.created, &judged.created);
                ledger.windows += windows;
                for finding in &verdict.by_trust {
                    if let FindingKind::Trust(kind) = finding.kind {
                        match ledger.trusted.iter_mut().find(|(k, _)| *k == kind) {
                            Some(entry) => entry.1 += finding.paths.len(),
                            None => ledger.trusted.push((kind, finding.paths.len())),
                        }
                    }
                }
                after = is_large_change(ledger);
                changed.clone_from(&ledger.changed);
            })
            .map_err(records)?;
        for finding in &verdict.by_trust {
            if let FindingKind::Trust(kind) = finding.kind {
                self.store
                    .r#use(
                        self.used_by.as_deref(),
                        &self.project,
                        &self.person,
                        kind,
                        false,
                        &finding.paths,
                    )
                    .map_err(records)?;
            }
        }
        if after {
            let paths = if before { &judged.changed } else { &changed };
            self.store
                .keep_paths(&self.project, &self.person, TrustKind::LargeChange, paths)
                .map_err(records)?;
        }
        let (store, root) = (Rc::clone(&self.store), self.root.clone());
        let ran: Ran = Rc::new(move |ok| {
            let (store, root, judged) = (Rc::clone(&store), root.clone(), judged.clone());
            Box::pin(async move {
                if !ok {
                    return Ok(());
                }
                let own = start(owned_content(judged)).await;
                store
                    .update(&root, |ledger| {
                        for (path, hash) in own {
                            match ledger.own.iter_mut().find(|(p, _)| *p == path) {
                                Some(entry) => entry.1 = hash,
                                None => ledger.own.push((path, hash)),
                            }
                        }
                    })
                    .map_err(records)
            })
        });
        Ok(ChatWriteRuling {
            refusal: None,
            ran: Some(ran),
        })
    }
}

/// The rest of a call that has to ask.
struct Question {
    gate: Gate,
    host: ChatWriteHost,
    sender: Option<String>,
    input: Value,
    chain: Option<Vec<BatchOperation>>,
    signal: Option<AbortSignal>,
}

impl Question {
    fn can_ask(&self) -> bool {
        if self.host.channel.interactive().is_none() {
            return false;
        }
        self.host
            .can_request_confirmation
            .as_ref()
            .is_none_or(|can| can(&self.gate.chat_id))
    }

    async fn put(self) -> Ruled {
        let gate = &self.gate;
        // Judged again: a question ahead of this one may have changed the answer.
        let seen = gate.judge().await?;
        let (judged, verdict) = gate.rule(seen)?;
        match verdict.verdict {
            VerdictKind::Approve => return gate.approve(judged, &verdict, 0),
            VerdictKind::Deny => {
                let closed = gate.store.read(&gate.root).map_err(records)?.closed;
                return Ok(ChatWriteRuling::refused(
                    if closed.as_deref() == Some("refused") {
                        REFUSED
                    } else {
                        UNAVAILABLE
                    },
                ));
            }
            VerdictKind::Ask => {}
        }
        if self.signal.as_ref().is_some_and(AbortSignal::aborted) || !self.can_ask() {
            return Ok(ChatWriteRuling::refused(UNAVAILABLE));
        }

        // Closed before the question goes out: a restart while it is open keeps it.
        gate.store
            .set_closed(&gate.root, Some(ClosedState::Open))
            .map_err(records)?;
        let answer = start({
            let channel = Rc::clone(&self.host.channel);
            let (chat_id, tool_name) = (gate.chat_id.clone(), gate.tool_name.clone());
            let (sender, input, chain) =
                (self.sender.clone(), self.input.clone(), self.chain.clone());
            let wait = ConfirmationWait {
                signal: self.signal.clone(),
                why: Some(verdict.reason.clone()),
            };
            async move {
                request_write_confirmation(
                    channel,
                    &chat_id,
                    sender.as_deref(),
                    &tool_name,
                    &input,
                    chain.as_deref(),
                    wait,
                )
                .await
            }
        })
        .await?;
        let mut earnable: Vec<TrustKind> = Vec::new();
        for finding in &verdict.asked {
            if let FindingKind::Trust(kind) = finding.kind
                && !earnable.contains(&kind)
            {
                earnable.push(kind);
            }
        }
        if answer != WriteConfirmationOutcome::Approved {
            let denied = answer == WriteConfirmationOutcome::Denied;
            gate.store
                .set_closed(
                    &gate.root,
                    Some(if denied {
                        ClosedState::Refused
                    } else {
                        ClosedState::Unanswered
                    }),
                )
                .map_err(records)?;
            if denied {
                for kind in &earnable {
                    gate.store
                        .forget(&gate.project, &gate.person, *kind)
                        .map_err(records)?;
                }
            }
            return Ok(ChatWriteRuling::refused(if denied {
                REFUSED
            } else {
                UNAVAILABLE
            }));
        }
        gate.store.set_closed(&gate.root, None).map_err(records)?;
        for kind in &earnable {
            let paths: Vec<String> = verdict
                .asked
                .iter()
                .filter(|f| f.kind == FindingKind::Trust(*kind))
                .flat_map(|f| f.paths.iter().cloned())
                .collect();
            gate.store
                .r#use(
                    gate.used_by.as_deref(),
                    &gate.project,
                    &gate.person,
                    *kind,
                    true,
                    &paths,
                )
                .map_err(records)?;
        }
        // One yes covers as many large-change windows as the call needs, counting what was
        // booked while the question was open.
        let ledger = gate.store.read(&gate.root).map_err(records)?.ledger;
        let totals = against_totals(judged.clone(), &ledger).totals;
        let needed = totals
            .files
            .div_ceil(BULK_CHANGED_FILES)
            .max(totals.deleted.div_ceil(BULK_DELETED_FILES))
            .saturating_sub(1)
            .saturating_sub(ledger.windows);
        let windows = if earnable.contains(&TrustKind::LargeChange) {
            needed.max(1)
        } else {
            0
        };
        gate.approve(judged, &verdict, windows)
    }
}

async fn canonical(path: String) -> String {
    // `await realpath(path)`: as in [`Gate::judge`].
    set_immediate().await;
    let real = std::future::ready(sb_log::node_fs::canonicalize(&path)).await;
    match real {
        Ok(real) => real.to_string_lossy().into_owned(),
        Err(_) => path,
    }
}

/// The interactive path loads a stored autonomous mode into the policy on each message; a
/// background run never does, so the profile is read here.
async fn is_autonomous_sender(
    host: ChatWriteHost,
    chat_id: String,
    user_id: Option<String>,
    identity_key: Option<String>,
) -> bool {
    if let Some(identity_key) = identity_key.as_deref().filter(|k| !k.is_empty())
        && host
            .dm_policy
            .is_autonomous_active(&chat_id, Some(identity_key))
    {
        return true;
    }
    if host
        .dm_policy
        .is_autonomous_active(&chat_id, user_id.as_deref())
    {
        return true;
    }
    let Some(profiles) = host.profiles else {
        return false;
    };
    let sender_key = user_id.unwrap_or_else(|| chat_id.clone());
    let stored = start({
        let profiles = Rc::clone(&profiles);
        let key = identity_key.unwrap_or_else(|| sender_key.clone());
        let defaults = host.autonomous_default;
        async move {
            resolve_autonomous_mode_with_default(&*profiles, &key, Some(defaults))
                .await
                .map_err(|e| e.to_string())
        }
    })
    .await;
    // `/autonomous` stores under the platform user id, which a linked identity differs from.
    let enabled = match stored {
        Ok(state) if state.enabled => Ok(true),
        Ok(_) => start(profiles.is_autonomous_mode(&sender_key))
            .await
            .map(|state| state.enabled)
            .map_err(|e| e.to_string()),
        Err(error) => Err(error),
    };
    enabled.unwrap_or_else(|error| {
        let mut meta = Meta::new();
        meta.insert("chatId", chat_id);
        meta.insert("error", error);
        let _ = get_logger_safe().warn(
            "Autonomous mode could not be read; the sender will be asked",
            Some(meta),
        );
        false
    })
}

/// Judges a write of work a person asked for in a chat, and asks them when it has to. `None`:
/// not such work, or nobody is to be asked (autonomous mode, `REQUIRE_EDIT_CONFIRMATION=false`),
/// and the call goes on as before.
///
/// # Errors
///
/// What the store or the judge threw.
pub async fn rule_on_chat_write(call: ChatWriteCall) -> Result<Option<ChatWriteRuling>, AppError> {
    let scope = scope();
    let scope = scope.as_deref();
    let host = scope
        .and_then(|s| s.host.clone())
        .unwrap_or_else(|| call.host.clone());
    let store = (host.chat_work)()?;
    let task_id = scope.and_then(|s| s.task_id.clone());
    let task = match &task_id {
        Some(task_id) => store.lineage_of(task_id).map_err(records)?,
        None => None,
    };
    // An interactive run is a person's message answered on the spot: no task to settle. A rerun
    // is in the lineage of the run it repeats.
    let run_id = scope
        .and_then(|s| s.continuing.clone())
        .or_else(|| call.run_id.clone())
        .unwrap_or_else(|| (host.random_uuid)());
    let used_by = if task.is_some() { task_id } else { None };
    let lineage = match task.or_else(|| scope.and_then(|s| s.interactive.as_deref()).cloned()) {
        Some(lineage) => Some(lineage),
        None if call.mode == "interactive" => Some(
            store
                .lineage_of(&run_id)
                .map_err(records)?
                .unwrap_or_else(|| sb_records::tasks::chat_work_store::Lineage {
                    root: lineage_of_run(&run_id),
                    sender: call.user_id.clone().unwrap_or_default(),
                }),
        ),
        None => None,
    };
    let delegation = call.tool_category.as_deref() == Some("delegation");
    let Some(lineage) = lineage.filter(|_| host.require_confirmation && !delegation) else {
        return Ok(None);
    };

    let chat_id = scope
        .and_then(|s| s.chat_id.clone())
        .unwrap_or_else(|| call.chat_id.clone());
    let sender = Some(lineage.sender).filter(|s| !s.is_empty());
    let identity_key = scope.and_then(|s| s.identity_key.clone());
    if start(is_autonomous_sender(
        host.clone(),
        chat_id.clone(),
        sender.clone(),
        identity_key,
    ))
    .await
    {
        return Ok(None);
    }

    let person = sender.clone().unwrap_or_else(|| chat_id.clone());
    let root = lineage.root;
    let project = start(canonical(host.source_project_path.clone())).await;
    let operations: Vec<Operation> = match &call.dispatched {
        Some(BatchParse::Ok { operations }) => operations
            .iter()
            .filter(|step| (call.is_write)(&step.tool))
            .map(|step| Operation {
                tool: step.tool.clone(),
                input: Value::Object(step.input.clone()),
            })
            .collect(),
        _ => vec![Operation {
            tool: call.tool_name.clone(),
            input: call.input.clone(),
        }],
    };
    let chain = match call.dispatched {
        Some(BatchParse::Ok { operations }) if call.tool_name != "batch_execute" => {
            Some(operations)
        }
        _ => None,
    };
    let gate = Gate {
        store,
        root: root.clone(),
        project,
        person,
        chat_id,
        tool_name: call.tool_name,
        used_by,
        operations,
        context: JudgeContext {
            root: call.project_path,
            source_root: host.source_project_path.clone(),
        },
    };

    let seen = gate.judge().await?;
    let (judged, verdict) = gate.rule(seen)?;
    if verdict.verdict == VerdictKind::Approve {
        return gate.approve(judged, &verdict, 0).map(Some);
    }

    // The wait for the queue and for the answer spends none of the run's own time budgets.
    let question = Question {
        gate,
        host,
        sender,
        input: call.input,
        chain,
        signal: call.signal,
    };
    // `return whileAskingAPerson(...)`: the async function takes over the promise it returns.
    let pending = start(while_asking_a_person(move || {
        one_at_a_time(root, question.put())
    }));
    yield_now().await;
    pending.await.map(Some)
}
