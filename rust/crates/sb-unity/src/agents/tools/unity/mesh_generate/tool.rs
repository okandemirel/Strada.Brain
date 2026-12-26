//! `unity_generate_mesh`: what it asks of its input, and which path builds.

use std::future::Future;
use std::pin::Pin;

use async_trait::async_trait;
use sb_codeintel::agents::tools::unity::meta_file_utils::{
    AssetImporter, ImporterMetaOptions, write_importer_meta,
};
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{self, Object, Value};
use sb_js::{JsString, path};
use sb_rt::start;

use super::geometry::{Mesh, normalize, rounded_box, vec3};
use super::local_lift::{DEFAULT_DIR, existing_mesh_path, mesh_name};
use super::obj::{model_meta, to_obj};
use super::organic::{OrganicField, math_min, organic_mesh};
use super::primitives::{capsule, cone, cylinder, sphere};
use super::{MESH_SHAPES, SPRITE_SHAPE_ALIASES};
use crate::agents::tools::unity::sprite_generate::{
    GeneratorOptions, OBJECT_PROTOTYPE_KEYS, strip_trailing_slashes,
};
use crate::agents::tools::unity::tool_input::{
    failed, fs_thrown, given, is_true, is_under_assets, joined, js, nullish, number_of, number_or,
    said, target_path, text_of, text_or, type_error,
};
use crate::assets_local::model_catalog::LocalModelKind;
use crate::fsx;

const DESCRIPTION: &str = include_str!("mesh.description.txt");
const SCHEMA: &str = include_str!("mesh.schema.json");

type Answer = Result<ToolExecutionResult, AppError>;

/// What a shape word stands for.
enum Shape {
    /// One of [`MESH_SHAPES`].
    Known(&'static str),
    /// A key every object inherits: the alias table answers it with no shape at all, and the
    /// call goes on without a mesh.
    Inherited,
}

#[derive(Clone, Default)]
pub struct MeshGenerateTool {
    pub(super) options: GeneratorOptions,
}

impl MeshGenerateTool {
    #[must_use]
    pub fn new(options: GeneratorOptions) -> MeshGenerateTool {
        MeshGenerateTool { options }
    }

    /// `execute`, as a future the fallback can hold inside itself.
    fn run(self, input: Object, context: ToolContext) -> Pin<Box<dyn Future<Output = Answer>>> {
        Box::pin(async move { self.answer(input, context).await })
    }

    async fn answer(self, input: Object, context: ToolContext) -> Answer {
        if context.read_only {
            return Ok(failed(
                "Error: mesh generation is disabled in read-only mode",
            ));
        }

        // The installed image-to-3D model is the default, the analytic shape the fallback.
        let explicit = given(&input, "provider").map(text_of).transpose()?;
        let auto = explicit.is_none();
        let available = || (self.options.local_available)(LocalModelKind::ImageTo3d);
        let provider = match &explicit {
            Some(provider) => provider.clone(),
            None => js(if available() { "local" } else { "procedural" }),
        };
        let local = provider == js("local");
        if !local && provider != js("procedural") {
            return Ok(failed("Error: provider must be 'procedural' or 'local'"));
        }
        // A knowing placeholder while a real mesh is one flag away.
        if explicit.is_some() && !local && !is_true(&input, "acceptPlaceholder") && available() {
            return Ok(failed(
                "Refused: a local image-to-3D model is installed, and an analytic primitive is \
                 placeholder-grade — the delivery gate measures it as placeholder art. Omit \
                 `provider` (local is the default) or, for a deliberate placeholder, pass \
                 acceptPlaceholder: true.",
            ));
        }
        if local {
            let (tool, asked, at) = (self.clone(), input.clone(), context.clone());
            let lifted = start(async move { tool.execute_local(&asked, &at).await }).await?;
            if lifted.is_error != Some(true) || !auto {
                return Ok(lifted);
            }
            // A failed lift does not degrade existing art.
            if let Some(kept) = existing_mesh_path(&context.project_path, &input)? {
                return Ok(failed(joined(&[
                    &js("Error: image-to-3D failed ("),
                    &lifted.content.slice(0, Some(160)),
                    &js("), and "),
                    &kept,
                    &js(
                        " already holds a usable mesh — it was KEPT. To replace it with an \
                         analytic placeholder deliberately, pass provider: \"procedural\" with \
                         acceptPlaceholder: true.",
                    ),
                ])));
            }
            let mut again = input.clone();
            again.insert("provider", "procedural");
            again.insert("acceptPlaceholder", true);
            let tool = self.clone();
            let mut fallback = start(tool.run(again, context)).await?;
            if fallback.is_error != Some(true) {
                fallback.content = joined(&[
                    &fallback.content,
                    &js(" PLACEHOLDER: the local model failed ("),
                    &lifted.content.slice(0, Some(160)),
                    &js("), so this is an analytic shape."),
                ]);
            }
            return Ok(fallback);
        }
        // The same guard with no local model at all.
        if auto
            && !is_true(&input, "acceptPlaceholder")
            && let Some(kept) = existing_mesh_path(&context.project_path, &input)?
        {
            return Ok(failed(joined(&[
                &js("Error: "),
                &kept,
                &js(
                    " already holds a usable mesh and no local image-to-3D model is installed, so \
                     the only thing on offer here is an analytic placeholder — the existing mesh \
                     was KEPT. Install a model (`strada assets-local-setup`), or pass provider: \
                     \"procedural\" with acceptPlaceholder: true to replace it deliberately.",
                ),
            ])));
        }
        self.procedural(&input, &context, auto).await
    }

    /// The rest of `execute`: the analytic shapes.
    async fn procedural(&self, input: &Object, context: &ToolContext, auto: bool) -> Answer {
        let Some(raw_name) = mesh_name(input)? else {
            return Ok(failed(
                "Error: name must start with a letter and contain only letters, digits, _ or - \
                 (e.g. 'Barrel')",
            ));
        };
        let dir_rel = text_or(input, "path", DEFAULT_DIR)?;
        if !is_under_assets(&dir_rel) {
            return Ok(failed("Error: path must be under Assets/"));
        }

        let shape_input = text_or(input, "shape", "")?;
        let named = |name: &str| {
            MESH_SHAPES
                .into_iter()
                .find(|shape| *shape == name)
                .map(Shape::Known)
        };
        let word = shape_input.to_string_lossy();
        // A lone surrogate reads as U+FFFD, which no shape word holds.
        let shape = named(&word).or_else(|| {
            match SPRITE_SHAPE_ALIASES.iter().find(|(from, _)| *from == word) {
                Some((_, to)) => named(to),
                None => OBJECT_PROTOTYPE_KEYS
                    .contains(&word.as_str())
                    .then_some(Shape::Inherited),
            }
        });
        let Some(shape) = shape else {
            return Ok(failed(joined(&[
                &js("Error: unknown shape \""),
                &shape_input,
                &js(&format!(
                    "\" — mesh shapes are {}; for flat 2D art use unity_generate_sprite instead.",
                    MESH_SHAPES.join(", ")
                )),
            ])));
        };
        let alias_note = match shape {
            Shape::Known(built) if js(built) != shape_input => joined(&[
                &js(" Note: \""),
                &shape_input,
                &js(&format!(
                    "\" is a sprite shape; built as mesh shape \"{built}\" — use \
                     unity_generate_sprite for a flat one."
                )),
            ]),
            _ => JsString::new(),
        };

        let finite_or = |value: f64, otherwise: f64, of: fn(f64) -> f64| {
            if value.is_finite() {
                of(value)
            } else {
                otherwise
            }
        };
        let size = finite_or(number_or(input, "size", 1.0)?, 1.0, |v| v.clamp(0.05, 10.0));
        let detail = finite_or(number_or(input, "detail", 16.0)?, 16.0, |v| {
            sb_js::number::round(v).clamp(4.0, 48.0)
        });
        let roundness = finite_or(number_or(input, "roundness", 0.4)?, 0.4, |v| {
            v.clamp(0.0, 1.0)
        });

        let mut mesh: Option<Mesh> = match shape {
            Shape::Inherited => None,
            Shape::Known(shape) => Some(match shape {
                "rounded-box" => rounded_box(size, detail.min(12.0), roundness),
                "sphere" => sphere(
                    size / 2.0,
                    detail,
                    sb_js::number::round(detail * 0.75).max(3.0),
                ),
                "capsule" => capsule(
                    size * 0.35,
                    size,
                    detail,
                    sb_js::number::round(detail / 3.0).max(2.0),
                ),
                "cylinder" => cylinder(size / 2.0, size, detail, true),
                "cone" => cone(size / 2.0, size, detail),
                _ => match organic(input)? {
                    Ok(mesh) => mesh,
                    Err(refusal) => return Ok(refusal),
                },
            }),
        };

        // A silhouette change only when this call asks for one.
        let width_input = number_of(input.get("widthScale"));
        // A throw here is inside the original's `try`, and dropped.
        if let Ok(width_input) = width_input.as_ref().map(|w| *w) {
            let width = if width_input.is_finite() {
                width_input.clamp(0.5, 1.5)
            } else {
                1.0
            };
            if let Some(mesh) = mesh.as_mut().filter(|_| width != 1.0) {
                for v in &mut mesh.vertices {
                    v.x *= width;
                    v.z *= width;
                    v.y *= 2.0 - width;
                }
                // Normals take the inverse-transpose.
                for n in &mut mesh.normals {
                    *n = normalize(vec3(n.x / width, n.y / (2.0 - width), n.z / width));
                }
            }
        }

        let rel_file = joined(&[
            &strip_trailing_slashes(&dir_rel),
            &js(&format!("/{raw_name}.obj")),
        ]);
        let full_path = match target_path(context, &rel_file, &dir_rel).await? {
            Ok(full_path) => full_path,
            Err(refusal) => return Ok(refusal),
        };

        let written = || -> Result<ToolExecutionResult, String> {
            // The guid is reused, and an authored ModelImporter meta kept whole.
            fsx::mkdirs(&path::dirname(&full_path)).map_err(|e| fs_thrown(e).message)?;
            let meta = write_importer_meta(
                &format!("{full_path}.meta"),
                AssetImporter::ModelImporter,
                &model_meta,
                ImporterMetaOptions::default(),
            )
            .map_err(|e| e.to_string())?;
            let Some(mesh) = &mesh else {
                return Err("Cannot read properties of undefined (reading 'vertices')".to_owned());
            };
            fsx::write(&full_path, to_obj(mesh, &raw_name).as_bytes())
                .map_err(|e| fs_thrown(e).message)?;
            let mut out = js("Mesh written: ");
            out.push(&rel_file);
            out.push_str(&format!(
                " (+ .meta, guid {}…, {} verts, {} tris). Unity imports it as a model on next \
                 refresh. Place it on a child of the element's prefab with a smooth/Lit material \
                 — an unreferenced mesh draws nothing.",
                meta.guid.chars().take(8).collect::<String>(),
                mesh.vertices.len(),
                mesh.faces.len()
            ));
            out.push(&alias_note);
            if auto {
                out.push_str(
                    " PLACEHOLDER: no local image-to-3D model is installed (run `strada \
                     assets-local-setup`), so this is an analytic shape, not art.",
                );
            }
            Ok(said(out))
        };
        Ok(written().unwrap_or_else(|message| {
            failed(format!("Error: mesh write failed: {message}").as_str())
        }))
    }
}

/// The `organic` case: the fields checked and marched, or the refusal.
fn organic(input: &Object) -> Result<Result<Mesh, ToolExecutionResult>, AppError> {
    let raw = match input.get("fields") {
        Some(Value::Array(items)) if !items.is_empty() => items,
        _ => {
            return Ok(Err(failed(
                "Error: shape 'organic' needs fields — the blobs of the build, e.g. \
                 [{\"pos\":[0,0.2,0],\"radii\":[0.11,0.24,0.11]}, \
                 {\"pos\":[0,0.47,0],\"radii\":[0.33,0.13,0.33]}]",
            )));
        }
    };
    let mut fields = Vec::new();
    for field in raw.iter() {
        let numbers = |key: &str| -> Result<Vec<f64>, AppError> {
            let value = match field {
                Value::Null | Value::Undefined => {
                    let which = if matches!(field, Value::Null) {
                        "null"
                    } else {
                        "undefined"
                    };
                    return Err(type_error(format!(
                        "Cannot read properties of {which} (reading '{key}')"
                    )));
                }
                other => other.get(key),
            };
            match value {
                Some(Value::Array(items)) => {
                    items.iter().map(|item| number_of(Some(item))).collect()
                }
                _ => Ok(Vec::new()),
            }
        };
        let (pos, radii) = (numbers("pos")?, numbers("radii")?);
        let (Ok(pos), Ok(radii)) = (<[f64; 3]>::try_from(pos), <[f64; 3]>::try_from(radii)) else {
            return Ok(Err(bad_field()));
        };
        if pos.iter().any(|v| !v.is_finite()) || radii.iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return Ok(Err(bad_field()));
        }
        if radii.iter().any(|v| *v > 10.0) {
            return Ok(Err(failed("Error: field radii must be ≤ 10 meters")));
        }
        fields.push(OrganicField { pos, radii });
    }
    if fields.len() > 24 {
        return Ok(Err(failed(
            "Error: max 24 fields per organic mesh (compose in the prefab instead)",
        )));
    }
    let iso_raw = match nullish(input, "iso") {
        Some(value) => number_of(Some(value))?,
        None => 0.5,
    };
    let iso = if iso_raw.is_finite() {
        iso_raw.clamp(0.1, 0.9)
    } else {
        0.5
    };
    // Fine enough to keep the smallest blob, coarse enough to stay fast.
    let min_radius = fields
        .iter()
        .flat_map(|f| f.radii)
        .fold(f64::INFINITY, math_min);
    let mesh = organic_mesh(&fields, iso, (min_radius / 4.0).max(0.01));
    if mesh.vertices.is_empty() {
        return Ok(Err(failed(
            "Error: no surface at this iso — the fields don't overlap enough. Lower iso (e.g. \
             0.3) or move the blobs closer.",
        )));
    }
    Ok(Ok(mesh))
}

fn bad_field() -> ToolExecutionResult {
    failed("Error: each field needs pos:[x,y,z] and radii:[rx,ry,rz] (finite numbers, radii > 0)")
}

#[async_trait(?Send)]
impl IToolBase for MeshGenerateTool {
    fn name(&self) -> String {
        "unity_generate_mesh".to_owned()
    }

    fn description(&self) -> String {
        DESCRIPTION.to_owned()
    }

    fn input_schema(&self) -> Object {
        match json::parse(SCHEMA) {
            Ok(Value::Object(ref schema)) => schema.clone(),
            _ => Object::new(),
        }
    }

    async fn execute(&self, input: Object, context: ToolContext) -> Answer {
        self.clone().run(input, context).await
    }
}

impl ITool for MeshGenerateTool {}
