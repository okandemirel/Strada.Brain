//! `learning/feedback/feedback-handler.ts`: thumbs up and down, teaching and correction stored,
//! and reactions handed to the pipeline.

use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::learning::feedback::response_attribution::WarnedRule;
use sb_contracts::learning::types::{CorrectionRecord, FeedbackSource, Instinct, ScopeType};
use sb_js::JsString;
use sb_js::json::{self, Value};

use crate::host::{date_now, random_hex};
use crate::learning::storage::learning_storage::{
    FeedbackRecord, LearningStorage, LearningStorageError,
};

/// What handling feedback throws: the storage's error, or a hook's.
#[derive(Debug, thiserror::Error)]
pub enum FeedbackError {
    #[error("{0}")]
    Storage(#[from] LearningStorageError),
    #[error("{}", .0.message)]
    Hook(AppError),
}

/// The response a reaction is on, as recorded when it was sent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReactionContext {
    pub run_id: Option<String>,
    pub requester_user_id: Option<String>,
    pub warned_rules: Option<Vec<WarnedRule>>,
}

/// Called once per reacted-to instinct, with the freshly read instinct.
pub type ReactionEvidenceHook = Rc<dyn Fn(Instinct, bool) -> Result<(), AppError>>;
/// Called for every attributable reaction: instinct, person, positive, context.
pub type HumanSignalHook = Rc<dyn Fn(&str, &str, bool, &ReactionContext) -> Result<(), AppError>>;
/// Called once per warn-tier rule the footer named: rule, person, accepted, context.
pub type WarningVerdictHook =
    Rc<dyn Fn(&WarnedRule, &str, bool, &ReactionContext) -> Result<(), AppError>>;

#[derive(Clone, Default)]
pub struct FeedbackHandlerOptions {
    pub on_reaction: Option<ReactionEvidenceHook>,
    pub on_human_signal: Option<HumanSignalHook>,
    pub on_warning_verdict: Option<WarningVerdictHook>,
}

/// A thumbs reaction, with the reacted-to response's context when it is known.
#[derive(Clone, Debug, PartialEq)]
pub struct ReactionParams {
    pub instinct_ids: Vec<String>,
    pub user_id: Option<String>,
    pub source: FeedbackSource,
    pub context: ReactionContext,
}

#[derive(Clone, Copy)]
enum Thumb {
    Up,
    Down,
}

fn feedback_id() -> String {
    let now = date_now();
    format!("fb_{}_{}", now, random_hex::<4>())
}

/// `JSON.stringify` of a list of ids.
fn id_list(ids: &[String]) -> Result<JsString, FeedbackError> {
    let list = Value::Array(ids.iter().map(|id| id.as_str().into()).collect());
    let text = json::stringify(&list).map_err(LearningStorageError::from)?;
    Ok(text.into())
}

/// `FeedbackHandler`.
pub struct FeedbackHandler {
    storage: LearningStorage,
    options: FeedbackHandlerOptions,
}

impl FeedbackHandler {
    pub fn new(storage: LearningStorage, options: FeedbackHandlerOptions) -> Self {
        FeedbackHandler { storage, options }
    }

    pub fn handle_thumbs_up(&self, params: &ReactionParams) -> Result<(), FeedbackError> {
        self.react(params, Thumb::Up)
    }

    pub fn handle_thumbs_down(&self, params: &ReactionParams) -> Result<(), FeedbackError> {
        self.react(params, Thumb::Down)
    }

    fn react(&self, params: &ReactionParams, thumb: Thumb) -> Result<(), FeedbackError> {
        let (positive, feedback_type) = match thumb {
            Thumb::Up => (true, "thumbs_up"),
            Thumb::Down => (false, "thumbs_down"),
        };
        // A reaction is evidence once per person, rule and direction; one nobody can be named
        // for moves nothing. Every event is still recorded.
        let user_id = params
            .user_id
            .as_deref()
            .map(sb_js::trim)
            .filter(|u| !u.is_empty());
        let context = &params.context;
        let warned_rules = context.warned_rules.as_deref().unwrap_or_default();
        // A rule the footer named is judged once, by the warning verdict below.
        let warned: HashSet<&str> = warned_rules
            .iter()
            .map(|r| r.instinct_id.as_str())
            .collect();
        let mut seen = HashSet::new();
        for instinct_id in &params.instinct_ids {
            if !seen.insert(instinct_id.as_str()) {
                continue;
            }
            let Some(instinct) = self.storage.get_instinct(instinct_id)? else {
                continue;
            };
            if let Some(user_id) = user_id
                && !warned.contains(instinct_id.as_str())
                && let Some(hook) = &self.options.on_human_signal
            {
                hook(instinct_id, user_id, positive, context).map_err(FeedbackError::Hook)?;
            }
            let Some(user_id) = user_id else {
                continue;
            };
            if self
                .storage
                .has_reaction_from(user_id, instinct_id, feedback_type)?
            {
                continue;
            }
            if let Some(hook) = &self.options.on_reaction {
                let fresh = self.storage.get_instinct(instinct_id)?.unwrap_or(instinct);
                hook(fresh, positive).map_err(FeedbackError::Hook)?;
            }
        }

        // The footer showed these warnings, so the reaction is also the verdict on them.
        if let Some(user_id) = user_id {
            let mut judged = HashSet::new();
            for rule in warned_rules {
                if !judged.insert(rule.instinct_id.as_str()) {
                    continue;
                }
                if let Some(hook) = &self.options.on_warning_verdict {
                    hook(rule, user_id, positive, context).map_err(FeedbackError::Hook)?;
                }
            }
        }

        self.storage.store_feedback(&FeedbackRecord {
            id: feedback_id(),
            r#type: feedback_type.to_owned(),
            user_id: params.user_id.clone(),
            instinct_ids: Some(id_list(&params.instinct_ids)?),
            content: None,
            scope_type: None,
            source: Some(params.source.as_str().to_owned()),
            created_at: date_now(),
        })?;
        Ok(())
    }

    /// Stores a teaching feedback record.
    pub fn handle_teaching(
        &self,
        content: JsString,
        scope_type: &ScopeType,
        user_id: Option<&str>,
    ) -> Result<(), FeedbackError> {
        self.storage.store_feedback(&FeedbackRecord {
            id: feedback_id(),
            r#type: "teaching".to_owned(),
            user_id: user_id.map(str::to_owned),
            instinct_ids: None,
            content: Some(content),
            scope_type: Some(scope_type.as_str().to_owned()),
            source: Some("natural_language".to_owned()),
            created_at: date_now(),
        })?;
        Ok(())
    }

    /// Stores a correction feedback record.
    pub fn handle_correction(&self, params: &CorrectionRecord) -> Result<(), FeedbackError> {
        let id = feedback_id();
        let instinct_ids = params.instinct_ids.as_deref().map(id_list).transpose()?;
        let mut content = JsString::from("original: ");
        content.push(&params.original);
        content.push_str(" | corrected: ");
        content.push(&params.corrected);
        self.storage.store_feedback(&FeedbackRecord {
            id,
            r#type: "correction".to_owned(),
            user_id: params.user_id.clone(),
            instinct_ids,
            content: Some(content),
            scope_type: None,
            source: Some(params.source.as_str().to_owned()),
            created_at: date_now(),
        })?;
        Ok(())
    }
}
