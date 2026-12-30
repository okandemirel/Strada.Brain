//! `campaign/campaign-planner.ts`: one LLM pass that turns a GDD into the milestone ladder.
//! Pure windowing and matching around an injected provider.

mod gdd_coverage;
mod gdd_window;
mod ladder;
mod prompts;

pub use gdd_coverage::{
    COVERAGE_ASK_WINDOW, CoverageGaps, CoverageIdentityOptions, CoverageMilestone,
    CoverageResolutionOptions, EvidenceBearingMilestone, closing_fact, looks_like_json_echo,
    names_content, quotable_facts_of, quote_is_about, requirement_tokens, says_it_is_not_there,
};
pub use gdd_window::{
    GDD_AUDIT_FULL_CHARS, GDD_BRIEF_CHUNK_CHARS, GDD_BRIEF_MAX_CHUNKS, split_gdd_sections,
    window_gdd,
};
pub use ladder::{CampaignPlanner, PlanningText, group_headings_into_milestones};
pub use prompts::{MAX_AUDIT_REQUIREMENTS, planner_system};
