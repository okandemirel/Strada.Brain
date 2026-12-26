//! `unity_prerender_frames`: the prerendered-frames pipeline as a tool. It renders a 3D
//! prefab to 2D frames in the project's own look, through an editor script written into the
//! project for the run and removed afterwards.

mod script;
mod tool;

pub use script::{
    Material, PrerenderStyle, StyleDefaults, StyleInput, build_render_script, material_for_shading,
    resolve_prerender_style,
};
pub use tool::PrerenderFramesTool;
