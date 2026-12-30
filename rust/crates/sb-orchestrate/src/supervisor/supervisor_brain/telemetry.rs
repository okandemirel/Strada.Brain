//! The frames that narrate a run. A frame without the conversation scope names no board the
//! monitor bridge knows, so every portal identity would get it.

use std::collections::HashMap;

use sb_contracts::dashboard::workspace_events::{
    MonitorAgentActivity, ProgressNarrative, WorkspaceEvent,
};
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus, SupervisorContext};
use sb_goals::supervisor::supervisor_types::{CapabilityTag, TaggedGoalNode};
use sb_js::JsString;
use sb_rt::{date_now, start};

use crate::supervisor::provider_assigner::ProviderAssigner;
use crate::supervisor::supervisor_brain::SupervisorBrain;

/// `scope ? { conversationId: scope } : {}`.
fn scoped(scope: &str) -> Option<String> {
    (!scope.is_empty()).then(|| scope.to_string())
}

impl SupervisorBrain {
    pub(crate) fn emit(&self, event: impl FnOnce() -> WorkspaceEvent) {
        if let Some(emitter) = self.emitter() {
            emitter.emit(&event());
        }
    }

    pub(crate) fn emit_activity(
        &self,
        scope: &str,
        detail: &JsString,
        task_id: &str,
        action: &str,
    ) {
        self.emit(|| {
            WorkspaceEvent::MonitorAgentActivity(MonitorAgentActivity {
                task_id: (!task_id.is_empty()).then(|| task_id.to_string()),
                action: action.to_string(),
                tool: None,
                detail: detail.clone(),
                timestamp: date_now(),
                conversation_id: scoped(scope),
            })
        });
    }

    pub(crate) fn emit_narrative(
        &self,
        scope: &str,
        narrative: &JsString,
        lang: &str,
        node_id: Option<&str>,
    ) {
        self.emit(|| {
            WorkspaceEvent::ProgressNarrative(ProgressNarrative {
                node_id: node_id.filter(|id| !id.is_empty()).map(str::to_string),
                narrative: narrative.clone(),
                lang: lang.to_string(),
                conversation_id: scoped(scope),
                milestone: None,
            })
        });
    }
}

/// `await this.reportUpdate(context, markdown)` is `start(report_update(..)).await`. Progress
/// updates are best-effort: a failure is dropped.
pub(crate) async fn report_update(context: SupervisorContext, markdown: JsString) {
    let reported = context
        .report_update
        .as_ref()
        .and_then(|report| report(markdown));
    match reported {
        Some(reported) => {
            let _ = start(reported).await;
        }
        None => start(async {}).await,
    }
}

pub(crate) fn record_provider_outcomes(
    assigner: &ProviderAssigner,
    nodes: &[TaggedGoalNode],
    results: &[NodeResult],
) {
    let tags: HashMap<&str, &[CapabilityTag]> = nodes
        .iter()
        .map(|node| (node.id.as_str(), node.capability_profile.primary.as_slice()))
        .collect();
    for result in results {
        let Some(tags) = tags.get(result.node_id.as_str()) else {
            continue;
        };
        if tags.is_empty() || result.status == NodeStatus::Skipped {
            continue;
        }
        assigner.record_outcome(&result.provider, tags, result.status == NodeStatus::Ok);
    }
}
