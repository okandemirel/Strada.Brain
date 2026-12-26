//! `mesh-generate.ts`: procedural low-poly meshes, and the local image-to-3D path, written
//! into `Assets/` as Wavefront OBJ with a model-importer `.meta`.

mod geometry;
mod local_lift;
mod obj;
mod organic;
mod primitives;
mod tool;

pub use organic::OrganicField;
pub use tool::MeshGenerateTool;

/// `MESH_SHAPES`.
pub const MESH_SHAPES: [&str; 6] = [
    "rounded-box",
    "sphere",
    "capsule",
    "cylinder",
    "cone",
    "organic",
];

/// A sprite shape handed to the mesh tool, and its nearest solid.
pub const SPRITE_SHAPE_ALIASES: [(&str, &str); 6] = [
    ("square", "rounded-box"),
    ("rounded", "rounded-box"),
    ("circle", "sphere"),
    ("ring", "cylinder"),
    ("triangle", "cone"),
    ("capsule", "capsule"),
];
