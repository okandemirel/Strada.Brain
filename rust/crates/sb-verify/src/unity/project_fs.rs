//! The I/O of the scene checks (`agents/autonomy/scene-wiring.ts`), injectable so tests need no
//! project on disk.

pub use crate::agents::autonomy::project_walk::Matcher;
use crate::agents::autonomy::project_walk::walk_following;
use crate::text::{exists, read_utf8};

/// Injected so the checks can be tested without a Unity project on disk.
pub trait SceneWiringIo {
    /// Files under `dir`. With `matches`, only matching files are listed and, for the on-disk
    /// walk, the budget counts matches rather than every file seen.
    fn list_files(&self, dir: &str, matches: Option<&Matcher<'_>>) -> Vec<String>;
    fn read_file(&self, path: &str) -> std::io::Result<String>;
    fn exists(&self, path: &str) -> bool;
}

/// The default walk's match budget and visit cap; a replayed walk uses the same.
pub const SCENE_WALK_BUDGET: usize = 12_000;
pub const SCENE_WALK_VISIT_CAP: usize = 60_000;

/// The scene checks' on-disk reader.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultSceneIo;

impl SceneWiringIo for DefaultSceneIo {
    fn list_files(&self, dir: &str, matches: Option<&Matcher<'_>>) -> Vec<String> {
        walk_following(dir, matches, SCENE_WALK_BUDGET, SCENE_WALK_VISIT_CAP).files
    }

    fn read_file(&self, path: &str) -> std::io::Result<String> {
        read_utf8(path)
    }

    fn exists(&self, path: &str) -> bool {
        exists(path)
    }
}

/// The same bounded walk, for a reader outside this module (the project inventory).
pub fn walk_files_for_inventory(
    dir: &str,
    budget: usize,
    matches: Option<&Matcher<'_>>,
) -> Vec<String> {
    walk_following(dir, matches, budget, SCENE_WALK_VISIT_CAP).files
}
