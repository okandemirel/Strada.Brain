//! The I/O of the delivery measurement and its walk.

use std::cell::Cell;

use crate::agents::autonomy::asset_provenance::{
    AudioClipMeasure, is_procedural_mesh_file, measure_audio_clip,
};
use crate::agents::autonomy::project_walk::{Matcher, walk_following};
use crate::text::{exists, read_utf8};
use crate::unity::project_fs::SceneWiringIo;

use super::media::png::{PngGrade, classify_png};

/// Unity's own asset libraries: f000… = "unity default resources", e000… =
/// `unity_builtin_extra`, d000… = "unity editor resources".
pub const UNITY_BUILT_IN_GUIDS: [&str; 3] = [
    "0000000000000000f000000000000000",
    "0000000000000000e000000000000000",
    "0000000000000000d000000000000000",
];

/// How many matching files one walk may return. Hitting it is REPORTED.
pub const ASSET_WALK_BUDGET: usize = 20_000;

/// How many directory entries one walk may visit before it stops.
pub const WALK_VISIT_CAP: usize = 120_000;

thread_local! {
    /// Set by the last walk when it stopped on the visit cap; the caller discloses it.
    static LAST_WALK_VISIT_CAP_HIT: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn last_walk_visit_cap_hit() -> bool {
    LAST_WALK_VISIT_CAP_HIT.get()
}

pub(crate) fn set_last_walk_visit_cap_hit(hit: bool) {
    LAST_WALK_VISIT_CAP_HIT.set(hit);
}

pub(crate) fn walk(dir: &str, matches: Option<&Matcher<'_>>, budget: usize) -> Vec<String> {
    let walked = walk_following(dir, matches, budget, WALK_VISIT_CAP);
    set_last_walk_visit_cap_hit(walked.visit_cap_hit);
    walked.files
}

/// The shape the sibling scene checks use, with three measurers a caller that read the art ahead
/// of time answers without touching the disk again.
pub trait BuiltAsSpecifiedIo: SceneWiringIo {
    fn classify_png(&self, abs_path: &str) -> PngGrade {
        classify_png(abs_path)
    }

    fn measure_audio_clip(&self, abs_path: &str) -> AudioClipMeasure {
        measure_audio_clip(abs_path)
    }

    fn is_procedural_mesh(&self, abs_path: &str) -> bool {
        is_procedural_mesh_file(abs_path)
    }
}

/// The on-disk reader every measurement uses by default. A negative control can wrap it.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultBuiltAsSpecifiedIo;

impl SceneWiringIo for DefaultBuiltAsSpecifiedIo {
    fn list_files(&self, dir: &str, matches: Option<&Matcher<'_>>) -> Vec<String> {
        walk(dir, matches, ASSET_WALK_BUDGET)
    }

    fn read_file(&self, path: &str) -> std::io::Result<String> {
        read_utf8(path)
    }

    fn exists(&self, path: &str) -> bool {
        exists(path)
    }
}

impl BuiltAsSpecifiedIo for DefaultBuiltAsSpecifiedIo {}
