//! GDD windowing. The window and the section cutter are `sb-values`'s, which lower crates call
//! too.

pub use sb_values::campaign::campaign_planner::{
    GDD_AUDIT_FULL_CHARS, GDD_BRIEF_CHUNK_CHARS, GDD_BRIEF_MAX_CHUNKS, split_gdd_sections,
    window_gdd,
};

/// A document up to this goes to the planner whole.
pub(super) const GDD_FULL_CHARS: usize = 150_000;
