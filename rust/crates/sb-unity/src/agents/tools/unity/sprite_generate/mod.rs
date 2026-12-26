//! `sprite-generate.ts`: procedural and local-model sprite generation for the autonomous
//! game-build path, written straight into `Assets/` with a `.meta` that imports it as a Sprite.
//!
//! The procedural output is deliberately placeholder-grade: one filled shape per element, its
//! shape and colour picked from the name (the colour from the style profile's palette when
//! there is one).

mod draw_pipeline;
mod meta;
mod png;
mod prompt;
mod provider;
mod raster;
mod target;
pub(crate) mod tool;
pub(crate) use draw_pipeline::strip_trailing_slashes;
pub(crate) use raster::OBJECT_PROTOTYPE_KEYS;
pub(crate) use target::starts_under_assets;
pub(crate) use tool::is_sprite_name;

pub use meta::sprite_meta;
pub use png::{RgbaSizeMismatch, encode_png};
pub use prompt::{default_negative, default_prompt, reads_as_report, style_notes_for_prompt};
pub use provider::{
    GeneratorOptions, LocalAvailability, LocalRunnerLike, SpecFor, real_local_availability,
};
pub use raster::{FinishOptions, Grid, MESH_SHAPE_ALIASES, Rgb, SPRITE_SHAPES, finish_grid};
pub use target::{
    SameStemPlaceholder, find_same_stem_placeholder, is_png_named, split_sprite_target,
};
pub use tool::{SPRITE_BATCH_MAX, SpriteGenerateTool};
