//! `unity_bind_sprite` and `unity_place_prefab`: the serialized files edited directly, in
//! Unity 6's own shapes, and verified by re-reading what was written.

pub mod ops;
pub mod tools;

pub use super::unity_yaml::document::{
    UnityDoc, UnityDocs, fresh_file_id, join_unity_docs, meta_guid, split_unity_docs, yaml_scalar,
    yaml_string,
};
pub use super::unity_yaml::sprite_meta::{
    SINGLE_SPRITE_FILE_ID, SpriteTableEntry, ensure_sprite_importer, resolve_sprite_file_id,
    sprite_name_table, sprite_ref,
};
pub use ops::{
    BindOptions, BindSpriteResult, PlaceOptions, PlacePrefabResult, PrefabRoot, bind_sprite,
    place_prefab, prefab_root, sprite_renderer_doc,
};
pub use tools::{BindSpriteTool, PlacePrefabTool};
