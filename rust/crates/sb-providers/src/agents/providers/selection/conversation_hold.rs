//! `agents/providers/selection/conversation-hold.ts`: one choice per conversation.

use std::cell::RefCell;
use std::collections::HashSet;

use sb_contracts::AppError;
use sb_rt::learning::run_provenance::run_provenance;
use sb_rt::{ambient_of, ambient_scope};

use super::model_chooser::ModelPick;
use super::model_facts::feed_model_id;
use crate::agents::providers::ordered::Map;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectionRun {
    pub chat_id: String,
    pub conversation_id: Option<String>,
    pub task_run_id: Option<String>,
    /// A supervisor node: its own conversation, not chosen for yet.
    pub delegated: Option<bool>,
}

/// Runs `run_fn` as part of `run`'s conversation, what it starts included.
pub fn with_selection_conversation<T>(run: SelectionRun, run_fn: impl FnOnce() -> T) -> T {
    ambient_scope(run, run_fn)
}

pub fn selection_run() -> Option<SelectionRun> {
    ambient_of::<SelectionRun>().map(|run| (*run).clone())
}

/// The running conversation's key; `None` outside one.
pub fn conversation_key() -> Option<String> {
    let run = selection_run()?;
    let unattended = run_provenance().and_then(|p| p.unattended) == Some(true);
    Some(match run.task_run_id.filter(|id| !id.is_empty()) {
        Some(task) if unattended => format!("run\u{0}{task}"),
        _ => format!(
            "chat\u{0}{}\u{0}{}",
            run.chat_id,
            run.conversation_id.unwrap_or_default()
        ),
    })
}

pub const HOLD_IDLE_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
const MAX_CONVERSATIONS: usize = 2000;

pub fn seat_model_key(seat: &str, model: &str) -> String {
    format!("{seat}\u{0}{}", feed_model_id(seat, model))
}

/// What a held choice says it runs.
pub trait Picked: Clone {
    fn seat_model(&self) -> (&str, &str);
}

impl Picked for ModelPick {
    fn seat_model(&self) -> (&str, &str) {
        (&self.seat, &self.model)
    }
}

#[derive(Clone)]
struct Decision<T> {
    pick: Option<T>,
    baseline: String,
}

#[derive(Clone)]
struct Held<T> {
    /// What the owner's setting was when the choice was made.
    signature: String,
    /// Absent until a choice is made, and again once it must be made anew.
    decision: Option<Decision<T>>,
    failed: HashSet<String>,
    used_at: f64,
}

pub struct ConversationHolds<T> {
    held: RefCell<Map<String, Held<T>>>,
    now: Box<dyn Fn() -> f64>,
}

impl<T: Picked> ConversationHolds<T> {
    pub fn new(now: Box<dyn Fn() -> f64>) -> Self {
        Self {
            held: RefCell::default(),
            now,
        }
    }

    /// The conversation's choice, made by `decide` when it has none, or when the one it has
    /// no longer `stands`.
    pub fn choose(
        &self,
        key: &str,
        signature: &str,
        baseline: &str,
        decide: impl FnOnce(&HashSet<String>) -> Result<Option<T>, AppError>,
        stands: impl FnOnce(Option<&T>) -> Result<bool, AppError>,
    ) -> Result<Option<T>, AppError> {
        let mut entry = self.entry(key, signature);
        if let Some(decision) = &entry.decision
            && !stands(decision.pick.as_ref())?
        {
            entry.decision = None;
            self.store(key, &entry);
        }
        if let Some(decision) = entry.decision {
            return Ok(decision.pick);
        }
        let pick = decide(&entry.failed)?;
        // What `decide` recorded against the conversation meanwhile is kept.
        let mut entry = self.held.borrow().get(key).cloned().unwrap_or(entry);
        entry.decision = Some(Decision {
            pick: pick.clone(),
            baseline: baseline.to_owned(),
        });
        self.store(key, &entry);
        Ok(pick)
    }

    pub fn failed_here(&self, key: &str, seat: &str, model: &str) -> bool {
        self.held
            .borrow()
            .get(key)
            .is_some_and(|held| held.failed.contains(&seat_model_key(seat, model)))
    }

    /// A model failed this conversation: it is not picked for it again.
    pub fn failed(&self, key: &str, seat: &str, model: &str) {
        let Some(mut entry) = self.held.borrow().get(key).cloned() else {
            return;
        };
        let failed = seat_model_key(seat, model);
        entry.failed.insert(failed.clone());
        let decision = entry.decision.as_ref();
        let picked = decision.and_then(|d| d.pick.as_ref()).map(|pick| {
            let (seat, model) = pick.seat_model();
            seat_model_key(seat, model)
        });
        if picked.as_ref() == Some(&failed) {
            if let Some(decision) = &mut entry.decision {
                decision.pick = None;
            }
        } else if decision.is_some_and(|d| d.pick.is_none() && d.baseline == failed) {
            entry.decision = None;
        }
        self.store(key, &entry);
    }

    fn store(&self, key: &str, entry: &Held<T>) {
        self.held.borrow_mut().set(key.to_owned(), entry.clone());
    }

    /// The conversation's entry, moved to the newest end.
    fn entry(&self, key: &str, signature: &str) -> Held<T> {
        let now = (self.now)();
        let mut held = self.held.borrow_mut();
        let mut entry = held
            .get(key)
            .filter(|e| now - e.used_at <= HOLD_IDLE_MS || (now - e.used_at).is_nan())
            .cloned()
            .unwrap_or_else(|| Held {
                signature: signature.to_owned(),
                decision: None,
                failed: HashSet::new(),
                used_at: now,
            });
        // The owner changed the chat's model: what was chosen against the old one is void.
        if entry.signature != signature {
            entry.signature = signature.to_owned();
            entry.decision = None;
        }
        entry.used_at = now;
        held.delete(key);
        held.set(key.to_owned(), entry.clone());
        if held.len() > MAX_CONVERSATIONS
            && let Some(oldest) = held.first_key()
        {
            held.delete(&oldest);
        }
        entry
    }
}
