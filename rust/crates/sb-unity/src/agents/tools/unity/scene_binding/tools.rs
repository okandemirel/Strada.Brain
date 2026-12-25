//! The two tools over [`super::ops`].

use async_trait::async_trait;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_rt::start;
use sb_security::security::path_guard::ValidatePathOptions;

use super::super::tool_input::{failed, nullish, number_of, said, text_or, validate};
use super::super::unity_yaml::document::{meta_guid, read_units};
use super::super::unity_yaml::sprite_meta::{ensure_sprite_importer, resolve_sprite_file_id};
use super::super::unity_yaml::test;
use super::ops::{BindOptions, PlaceOptions, bind_sprite, place_prefab, prefab_root};
use crate::fsx::exists;

/// `String(input[key] ?? "").replace(/\\/g, "/")`.
fn path_of(input: &Object, key: &str) -> Result<JsString, AppError> {
    let text = text_or(input, key, "")?;
    Ok(JsString::from_units(sb_js::jsre::replace_all_str(
        text.units(),
        &[u16::from(b'\\')],
        &[u16::from(b'/')],
    )))
}

/// The full path, or what to answer. `write`: this tool edits the file, not only reads it.
async fn checked(
    context: ToolContext,
    rel: JsString,
    write: bool,
) -> Result<Result<String, ToolExecutionResult>, AppError> {
    let options = ValidatePathOptions {
        allow_missing_parents: false,
        write,
    };
    let result = validate(&context, &rel, options).await?;
    Ok(if result.valid {
        Ok(result.full_path)
    } else {
        let error = result.error.as_deref().unwrap_or("path validation failed");
        Err(failed(format!("Error: {error}").as_str()))
    })
}

/// `typeof input[key] === "string" ? input[key] : undefined`.
fn string_of<'a>(input: &'a Object, key: &str) -> Option<&'a JsString> {
    match input.get(key) {
        Some(Value::String(s)) => Some(s),
        _ => None,
    }
}

fn schema(text: &str) -> Object {
    match json::parse(text) {
        Ok(Value::Object(ref schema)) => schema.clone(),
        _ => Object::new(),
    }
}

/// `{ content: \`Error: ${message}\`, isError: true }`, the `catch` of both tools.
fn caught(result: Result<ToolExecutionResult, AppError>) -> ToolExecutionResult {
    result.unwrap_or_else(|error| failed(format!("Error: {}", error.message).as_str()))
}

macro_rules! early {
    ($checked:expr) => {
        match $checked {
            Ok(full) => full,
            Err(answer) => return Ok(answer),
        }
    };
}

/// `unity_bind_sprite`.
#[derive(Clone, Copy, Debug, Default)]
pub struct BindSpriteTool;

fn bound(
    input: &Object,
    target: &str,
    target_rel: &JsString,
    sprite_rel: &JsString,
    meta_path: &str,
    guid: &str,
) -> Result<ToolExecutionResult, AppError> {
    let importer_fixed = ensure_sprite_importer(meta_path)?;
    let sprite_name = string_of(input, "spriteName").filter(|n| !n.units().is_empty());
    // Re-read the meta every call: a re-slice renumbers the sub-asset ids.
    let sprite_file_id = resolve_sprite_file_id(meta_path, sprite_name)?;
    let result = bind_sprite(
        target,
        guid,
        &BindOptions {
            object_name: string_of(input, "objectName").cloned(),
            add_renderer: Some(!matches!(
                input.get("addRenderer"),
                Some(Value::Bool(false))
            )),
            sprite_file_id: Some(sprite_file_id),
        },
    )?;
    let mut out: Vec<u16> = Vec::new();
    let mut push = |text: &[u16]| out.extend_from_slice(text);
    let units = |text: &str| -> Vec<u16> { text.encode_utf16().collect() };
    push(&units("Bound "));
    push(sprite_rel.units());
    if let Some(name) = sprite_name {
        push(&units(" sprite \""));
        push(name.units());
        push(&units("\""));
    }
    push(&units(&format!(
        " (guid {}…, fileID {}) to \"",
        sb_js::slice16(guid, 0, Some(8)),
        result.sprite_file_id
    )));
    push(result.game_object.units());
    push(&units("\" in "));
    push(target_rel.units());
    push(&units(&format!(
        ": SpriteRenderer &{}{}{}. Verified by re-reading the file. ",
        result.renderer_file_id,
        if result.added {
            " ADDED and registered on the GameObject"
        } else {
            " m_Sprite replaced"
        },
        if importer_fixed {
            "; the texture's importer was switched to Sprite"
        } else {
            ""
        }
    )));
    push(&units(if test(r"\.prefab$", "i", target_rel.units())? {
        "A prefab renders only where a scene places it — unity_place_prefab, or a config the bootstrapper instantiates."
    } else {
        "The scene now holds a renderer bound to project art."
    }));
    Ok(said(JsString::from_units(out)))
}

#[async_trait(?Send)]
impl IToolBase for BindSpriteTool {
    fn name(&self) -> String {
        "unity_bind_sprite".to_owned()
    }

    fn description(&self) -> String {
        include_str!("bind_sprite.description.txt").to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(include_str!("bind_sprite.schema.json"))
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(failed("Error: binding is disabled in read-only mode"));
        }
        let target_rel = path_of(&input, "target")?;
        let sprite_rel = path_of(&input, "sprite")?;
        if !test(r"\.(prefab|unity)$", "i", target_rel.units())? {
            return Ok(failed("Error: target must be a .prefab or .unity file"));
        }
        if !test(r"\.(png|jpg|jpeg|psd|tga)$", "i", sprite_rel.units())? {
            return Ok(failed(
                "Error: sprite must be a texture file (png/jpg/psd/tga)",
            ));
        }
        let target = early!(start(checked(context.clone(), target_rel.clone(), true)).await?);
        let sprite = early!(start(checked(context.clone(), sprite_rel.clone(), true)).await?);
        let missing = |rel: &JsString| {
            failed(format!("Error: {} does not exist", rel.to_string_lossy()).as_str())
        };
        if !exists(&target) {
            return Ok(missing(&target_rel));
        }
        if !exists(&sprite) {
            return Ok(missing(&sprite_rel));
        }
        let meta_path = format!("{sprite}.meta");
        let Some(guid) = meta_guid(&meta_path) else {
            return Ok(failed(
                format!(
                    "Error: {} has no .meta with a guid — Unity has not imported it. Write it through unity_generate_sprite or unity_import_asset_package, which produce the .meta.",
                    sprite_rel.to_string_lossy()
                )
                .as_str(),
            ));
        };
        Ok(caught(bound(
            &input,
            &target,
            &target_rel,
            &sprite_rel,
            &meta_path,
            &guid,
        )))
    }
}

impl ITool for BindSpriteTool {}

/// `unity_place_prefab`.
#[derive(Clone, Copy, Debug, Default)]
pub struct PlacePrefabTool;

/// `Number(pos.x ?? 0)` for the three axes of a truthy `position`.
fn position_of(value: Option<&Value>) -> Result<Option<[f64; 3]>, AppError> {
    let Some(value) = value else {
        return Ok(None);
    };
    Ok(match value {
        Value::Object(position) => {
            let axis = |key| nullish(position, key).map_or(Ok(0.0), |v| number_of(Some(v)));
            Some([axis("x")?, axis("y")?, axis("z")?])
        }
        // Any other value has no `x`, so every axis is 0, which is also the default.
        _ => None,
    })
}

fn placed(
    input: &Object,
    scene: &str,
    prefab: &str,
    scene_rel: &JsString,
    prefab_rel: &JsString,
    guid: &str,
) -> Result<ToolExecutionResult, AppError> {
    let root = prefab_root(&read_units(prefab)?)?;
    let name = string_of(input, "name").cloned();
    let position = position_of(input.get("position"))?;
    let result = place_prefab(scene, guid, &root, &PlaceOptions { name, position })?;
    let units = |text: &str| -> Vec<u16> { text.encode_utf16().collect() };
    let mut out = units("Placed ");
    out.extend_from_slice(prefab_rel.units());
    out.extend(units(" in "));
    out.extend_from_slice(scene_rel.units());
    out.extend(units(" as \""));
    out.extend_from_slice(result.name.units());
    out.extend(units(&format!(
        "\": PrefabInstance &{} (source guid {}…), stripped Transform &{}{}. Verified by re-reading the scene. Run unity_playmode_verify with capture to see it drawn.",
        result.prefab_instance_id,
        sb_js::slice16(guid, 0, Some(8)),
        result.stripped_transform_id,
        if result.root_registered {
            ", registered in SceneRoots"
        } else {
            " (scene has no SceneRoots block; older Unity orders roots itself)"
        }
    )));
    Ok(said(JsString::from_units(out)))
}

#[async_trait(?Send)]
impl IToolBase for PlacePrefabTool {
    fn name(&self) -> String {
        "unity_place_prefab".to_owned()
    }

    fn description(&self) -> String {
        include_str!("place_prefab.description.txt").to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(include_str!("place_prefab.schema.json"))
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(failed("Error: placement is disabled in read-only mode"));
        }
        let scene_rel = path_of(&input, "scene")?;
        let prefab_rel = path_of(&input, "prefab")?;
        if !test(r"\.unity$", "i", scene_rel.units())? {
            return Ok(failed("Error: scene must be a .unity file"));
        }
        if !test(r"\.prefab$", "i", prefab_rel.units())? {
            return Ok(failed("Error: prefab must be a .prefab file"));
        }
        let scene = early!(start(checked(context.clone(), scene_rel.clone(), true)).await?);
        let prefab = early!(start(checked(context.clone(), prefab_rel.clone(), false)).await?);
        let missing = |rel: &JsString| {
            failed(format!("Error: {} does not exist", rel.to_string_lossy()).as_str())
        };
        if !exists(&scene) {
            return Ok(missing(&scene_rel));
        }
        if !exists(&prefab) {
            return Ok(missing(&prefab_rel));
        }
        let Some(guid) = meta_guid(&format!("{prefab}.meta")) else {
            return Ok(failed(
                format!(
                    "Error: {} has no .meta with a guid",
                    prefab_rel.to_string_lossy()
                )
                .as_str(),
            ));
        };
        Ok(caught(placed(
            &input,
            &scene,
            &prefab,
            &scene_rel,
            &prefab_rel,
            &guid,
        )))
    }
}

impl ITool for PlacePrefabTool {}
