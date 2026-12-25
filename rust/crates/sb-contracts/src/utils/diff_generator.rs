//! The diff declarations of `utils/diff-generator.ts`.

use sb_js::JsString;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DiffStats {
    pub additions: f64,
    pub deletions: f64,
    pub modifications: f64,
    pub total_changes: f64,
    pub hunks: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileDiff {
    pub old_path: String,
    pub new_path: String,
    pub diff: JsString,
    pub stats: DiffStats,
    pub is_new: bool,
    pub is_deleted: bool,
    pub is_rename: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BatchDiff {
    pub files: Vec<FileDiff>,
    pub total_stats: DiffStats,
    pub summary: String,
}
