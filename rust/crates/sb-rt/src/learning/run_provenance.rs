//! `learning/run-provenance.ts`: which run is learning, so that what it learns can be told from
//! what an earlier run learned. It follows the chain of calls, not the arguments.

use sb_js::json::{Object, Value};

use crate::{ambient_of, ambient_scope};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunProvenance {
    /// The task whose run is learning: the id an exposure records as its own.
    pub run_id: Option<String>,
    /// The campaign the run serves, when it serves one.
    pub campaign_id: Option<String>,
    /// No person sends the next message: a campaign, daemon or agent run.
    pub unattended: Option<bool>,
}

impl RunProvenance {
    /// The object as the original builds it, in its key order.
    pub fn to_value(&self) -> Value {
        let mut out = Object::new();
        if let Some(run_id) = &self.run_id {
            out.insert("runId", run_id.as_str());
        }
        if let Some(campaign_id) = &self.campaign_id {
            out.insert("campaignId", campaign_id.as_str());
        }
        if let Some(unattended) = self.unattended {
            out.insert("unattended", unattended);
        }
        Value::Object(out)
    }
}

/// The fields of a task that say whose run it is.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProvenanceTask<'a> {
    pub id: &'a str,
    pub campaign_id: Option<&'a str>,
    pub agent_id: Option<&'a str>,
    pub origin: Option<&'a str>,
}

/// The identity of a task's run.
pub fn task_provenance(task: ProvenanceTask<'_>) -> RunProvenance {
    let unattended =
        task.campaign_id.is_some() || task.agent_id.is_some() || task.origin == Some("daemon");
    RunProvenance {
        run_id: Some(task.id.to_owned()),
        campaign_id: task.campaign_id.map(str::to_owned),
        unattended: unattended.then_some(true),
    }
}

/// The ambient value; `None` is `run(null, ...)`.
struct Current(Option<RunProvenance>);

/// Runs `run` with `provenance` as the identity of everything it starts. `None` says the work
/// belongs to no run of its own, so it does not inherit the caller's.
pub fn with_run_provenance<T>(provenance: Option<RunProvenance>, run: impl FnOnce() -> T) -> T {
    ambient_scope(Current(provenance), run)
}

/// The running task's identity, or nothing outside one.
pub fn run_provenance() -> Option<RunProvenance> {
    ambient_of::<Current>().and_then(|current| current.0.clone())
}

/// How a campaign is written in an instinct's tags.
pub const CAMPAIGN_TAG_PREFIX: &str = "campaign:";

/// [`provenance_tags_of`] for the running task.
pub fn provenance_tags(existing: &[String]) -> Vec<String> {
    provenance_tags_of(existing, run_provenance().as_ref())
}

/// The tags an instinct learned under `provenance` carries: what the caller asked for and, once,
/// the campaign. The run id is the origin field, never a tag.
pub fn provenance_tags_of(existing: &[String], provenance: Option<&RunProvenance>) -> Vec<String> {
    let mut tags = existing.to_vec();
    if let Some(campaign_id) = provenance.and_then(|p| p.campaign_id.as_deref())
        && !campaign_id.is_empty()
    {
        let tag = format!("{CAMPAIGN_TAG_PREFIX}{campaign_id}");
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    tags
}
