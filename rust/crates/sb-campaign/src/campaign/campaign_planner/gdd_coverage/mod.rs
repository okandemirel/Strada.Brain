//! What the finished ladder covers of what the GDD schedules.

mod audit;
mod evidence;

pub use audit::{
    COVERAGE_ASK_WINDOW, CoverageGaps, CoverageIdentityOptions, CoverageMilestone,
    CoverageResolutionOptions, looks_like_json_echo,
};
pub use evidence::{
    EvidenceBearingMilestone, closing_fact, names_content, quotable_facts_of, quote_is_about,
    requirement_tokens, says_it_is_not_there,
};
