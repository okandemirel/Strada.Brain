//! `agents/autonomy/built-as-specified.ts`: what the SHIPPED scenes actually render, measured
//! from the files Unity itself reads. Every number is a component or a guid counted in a file on
//! disk. Refusal is reserved for the strong, unambiguous case; everything softer is disclosure.

mod asset_graph;
mod code_scan;
mod media;
mod project_files;
mod refusals;
mod report;
mod tally;
mod unity_yaml;

pub use asset_graph::{is_scaffolding_scene, read_enabled_build_scenes};
pub use media::png::{
    PLACEHOLDER_BYTES_PER_OUTLINE, PLACEHOLDER_BYTES_PER_PIXEL, PLACEHOLDER_GRADE_RULE, PngContent,
    PngDimensions, PngGrade, PngImage, classify_png, classify_png_bytes, decode_png_rgba,
    is_placeholder_grade_png, measure_png_content, png_chunks_fit, read_png_dimensions,
};
pub use project_files::{
    ASSET_WALK_BUDGET, BuiltAsSpecifiedIo, DefaultBuiltAsSpecifiedIo, UNITY_BUILT_IN_GUIDS,
    WALK_VISIT_CAP,
};
pub use report::{
    ArtInventory, AssessOptions, BuiltAsSpecifiedReport, RuntimeSceneEvidence, SceneStructure,
    assess_built_as_specified, assess_built_as_specified_async, describe_scene_composition,
};
pub use unity_yaml::{
    ReferenceSource, UnityDocument, UnityRef, classify_ref, parse_unity_documents,
};

pub use super::art_direction::asks_for_flat_art;
pub use super::asset_provenance::{AudioClipMeasure, measure_audio_clip};
