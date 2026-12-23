//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct BatchDiff {
    pub files: Vec<crate::utils_diff_generator::FileDiff>,
    pub total_stats: crate::utils_diff_generator::DiffStats,
    pub summary: String,
}

#[derive(Clone)]
pub struct FileDiff {
    pub old_path: String,
    pub new_path: String,
    pub diff: String,
    pub stats: crate::utils_diff_generator::DiffStats,
    pub is_new: bool,
    pub is_deleted: bool,
    pub is_rename: bool,
}

#[derive(Clone)]
pub struct DiffStats {
    pub additions: f64,
    pub deletions: f64,
    pub modifications: f64,
    pub total_changes: f64,
    pub hunks: f64,
}
