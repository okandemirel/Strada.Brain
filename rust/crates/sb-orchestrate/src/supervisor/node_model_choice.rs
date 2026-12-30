//! `supervisor/node-model-choice.ts`: the model of one supervisor node. The assigner's pick is
//! the baseline; a node whose task names no risk is low-risk work, where a newcomer may be
//! tried.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_goals::supervisor::supervisor_types::{CapabilityTag, Preference, TaggedGoalNode};
use sb_js::JsString;
use sb_js::jsre::{self, RegExp};
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_identity::provider_record_key;
use sb_providers::agents::providers::selection::model_chooser::ChoiceRole;
use sb_providers::agents::providers::selection::model_selector::{
    PickedProviders, SubstitutionRequest,
};
use sb_providers::agents::providers::selection::model_verdicts::task_type_to_workload;
use sb_providers::agents::providers::selection::run_choice::choose_for_run;

use crate::supervisor::node_scope::supervisor_node_run_id;

thread_local! {
    static NAMED_RISK: RefCell<RegExp> = RefCell::new(jsre::fixed(
        r"\bcritical\b|\bsecurity\b|\bproduction\b|\breview carefully\b",
        "i",
    ));
}

fn names_risk(task: &JsString) -> bool {
    NAMED_RISK.with_borrow_mut(|re| {
        re.last_index = 0;
        re.test(task.units())
    })
}

/// The nodes whose work is verified under critical-only verification.
pub fn is_critical_node(node: &TaggedGoalNode) -> bool {
    let profile = &node.capability_profile;
    names_risk(&node.task)
        || (profile.preference == Preference::Quality && profile.confidence >= 0.7)
        || profile.primary.contains(&CapabilityTag::Reasoning)
        || profile.primary.contains(&CapabilityTag::Vision)
}

/// The run a plan's nodes belong to.
#[derive(Clone, Debug, Default)]
pub struct NodeRun {
    pub task_run_id: Option<String>,
    pub chat_id: String,
}

pub type NodeChoice = Rc<dyn Fn(TaggedGoalNode, &NodeRun) -> Result<TaggedGoalNode, AppError>>;

pub fn supervisor_node_choice(providers: Rc<dyn PickedProviders>) -> NodeChoice {
    let classifier = TaskClassifier::new();
    Rc::new(move |mut node: TaggedGoalNode, run: &NodeRun| {
        let Some(assigned) = node
            .assigned_provider
            .clone()
            .filter(|name| !name.is_empty())
        else {
            return Ok(node);
        };
        let task = classifier.classify(&node.task.to_string_lossy());
        let kind = task_type_to_workload(task.r#type);
        let vision = node
            .capability_profile
            .primary
            .contains(&CapabilityTag::Vision);
        let review = kind == WorkloadType::Review;
        let request = SubstitutionRequest {
            role: Some(if review {
                ChoiceRole::Unmeasured
            } else {
                ChoiceRole::Worker
            }),
            model: node.assigned_model.clone(),
            identity_key: Some(run.chat_id.clone()),
            vision: Some(vision),
            trial: Some(!review && !names_risk(&node.task) && !vision),
            task: Some(task),
            ..SubstitutionRequest::new(kind, provider_record_key(&assigned))
        };
        let id = supervisor_node_run_id(run.task_run_id.as_deref(), &run.chat_id, &node.node.id);
        if let Some(substitution) = choose_for_run(providers.as_ref(), &id, &request)? {
            node.assigned_provider = Some(substitution.pick.seat);
            node.assigned_model = Some(substitution.pick.model);
        }
        Ok(node)
    })
}
