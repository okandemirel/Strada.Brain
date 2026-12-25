//! `agents/autonomy/scene-wiring.ts`: whether a run delivered a game or a library. The walk is in
//! [`crate::unity::project_fs`], the rules in [`crate::unity::rules`].

pub use crate::unity::project_fs::{
    DefaultSceneIo, Matcher, SCENE_WALK_BUDGET, SCENE_WALK_VISIT_CAP, SceneWiringIo,
    walk_files_for_inventory,
};
pub use crate::unity::rules::bypass::{FrameworkBypass, assess_framework_bypass};
pub use crate::unity::rules::services::{UnregisteredService, assess_unregistered_services};
pub use crate::unity::rules::view_layer::{ViewLayerAssessment, assess_view_layer};
pub use crate::unity::rules::wiring::{
    ProblemKind, SceneWiringProblem, SceneWiringReport, assess_scene_wiring,
};
