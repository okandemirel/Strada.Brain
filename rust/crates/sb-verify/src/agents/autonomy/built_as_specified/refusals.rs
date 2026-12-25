//! The cases where refusing to deliver is the right answer.
//!
//! A. The shipped scenes place no world renderer, and nothing they reference renders either, or
//!    runtime scripts build the world from engine primitives.
//! B. Every renderer they place is a Unity built-in while the project holds art they never
//!    reach.
//! C. The sprite art is, in the overwhelming majority, placeholder shapes.
//!
//! All require the project to hold art at all. Everything softer is disclosure.

use std::collections::HashSet;

use sb_js::JsError;

use crate::agents::autonomy::art_direction::asks_for_flat_art;
use crate::text::plural;

use super::media::png::PLACEHOLDER_GRADE_RULE;
use super::report::{BuiltAsSpecifiedReport, describe_scene_composition};

/// UI renderers that amount to a game rather than a HUD.
const UI_ONLY_MIN_RENDERERS: usize = 3;
/// Share of placeholder-grade sprites (and minimum count) at which the art is placeholder art.
const PLACEHOLDER_REFUSAL_SHARE: f64 = 0.8;
const PLACEHOLDER_REFUSAL_MIN_SPRITES: usize = 10;

pub(crate) struct Totals<'a> {
    pub(crate) art_total: usize,
    pub(crate) unbound_total: usize,
    pub(crate) entry_scene: Option<&'a str>,
}

fn first(items: &[String], n: usize) -> impl Iterator<Item = &str> {
    items.iter().take(n).map(String::as_str)
}

pub(crate) fn structural_refusal(
    report: &BuiltAsSpecifiedReport,
    totals: &Totals<'_>,
) -> Option<String> {
    let shipped = &report.shipped_scenes;
    let renderers = report.shipped_renderers;
    let first_shipped = shipped.first()?;
    if totals.art_total == 0 {
        return None;
    }

    // The entry scene is build index 0, whatever it is.
    let entry_scene = totals.entry_scene.unwrap_or(&first_shipped.scene);
    let entry_record = report.scenes.iter().find(|s| s.scene == entry_scene);
    let note = match totals.entry_scene {
        Some(named) if first_shipped.scene != named => {
            if entry_record.is_some_and(|s| s.missing) {
                " — missing from disk"
            } else {
                " — itself test scaffolding"
            }
        }
        _ => "",
    };
    let entry = format!("entry scene (build index 0) {entry_scene}{note}");
    let entry_holds = entry_record.map_or_else(String::new, |s| {
        format!(" That scene holds {}.", describe_scene_composition(s))
    });
    let sample: Vec<&str> = first(&report.unbound_prefabs, 3)
        .chain(first(&report.unbound_models, 3))
        .chain(first(&report.unbound_sprites, 2))
        .collect();
    let unbound_text = if totals.unbound_total == 0 {
        "no unbound art".to_owned()
    } else {
        let example = if sample.is_empty() {
            String::new()
        } else {
            format!(" (e.g. {})", sample.join(", "))
        };
        format!(
            "{} prefabs, {} imported models and {} sprite textures that no enabled scene reaches{example}",
            report.unbound_prefabs.len(),
            report.unbound_models.len(),
            report.unbound_sprites.len()
        )
    };

    // UI canvases and video do not count as the world, and ONE runtime script touching
    // PrimitiveType does not turn a game into "primitives": two or more do.
    let ui_only = renderers.saturating_sub(report.shipped_world_renderers);
    let primitives_are_the_world = report.primitive_call_sites >= 2
        || (report.referenced_only_renderers == 0 && !report.primitive_scripts.is_empty());
    // …and only when the scenes bind the project's OWN art.
    let ui_binds_art = shipped
        .iter()
        .any(|s| s.resolved_art_refs > 0 || !s.models_bound.is_empty());
    let video_draws = ui_only > 0 && shipped.iter().any(|s| !s.video_clips_bound.is_empty());
    let ui_draws = (video_draws || (ui_only >= UI_ONLY_MIN_RENDERERS && ui_binds_art))
        && !primitives_are_the_world;
    if report.shipped_world_renderers == 0
        && !ui_draws
        && (report.referenced_only_renderers == 0 || primitives_are_the_world)
    {
        let ui_note = if ui_only > 0 {
            format!("; {ui_only} UI CanvasRenderer/VideoPlayer do not count")
        } else {
            String::new()
        };
        let primitives = if report.primitive_scripts.is_empty() {
            String::new()
        } else {
            format!(
                " What is visible at runtime is built by {} script(s) calling GameObject.CreatePrimitive ({}) — engine primitives, not the game's art.",
                report.primitive_scripts.len(),
                first(&report.primitive_scripts, 3)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let referenced = if report.referenced_only_renderers > 0 {
            format!(
                " {} renderer(s) do exist in prefabs the scenes reference but never place; bind them in the scene (or prove at runtime that they are what the player sees) instead of drawing primitives.",
                report.referenced_only_renderers
            )
        } else {
            String::new()
        };
        let art = &report.art_inventory;
        return Some(format!(
            "The shipped scenes render NOTHING: across {} enabled non-scaffolding scene{} — {entry} — there are 0 world renderer \
components (0 MeshRenderer/SkinnedMeshRenderer, 0 SpriteRenderer{ui_note}), in the scenes themselves and in \
every prefab they place.{entry_holds} Meanwhile the project holds {} prefabs, {} imported models and {} sprite textures, of \
which {unbound_text}.{primitives}{referenced} Deterministic path: unity_bind_sprite (a prefab's SpriteRenderer → a real sprite) and unity_place_prefab \
(that prefab into the entry scene) — no Editor, verified on write; then unity_playmode_verify with capture.",
            shipped.len(),
            plural(shipped.len()),
            art.prefabs,
            art.models,
            art.sprites,
        ));
    }

    if report.shipped_project_refs == 0
        && report.shipped_built_in_refs > 0
        && totals.unbound_total > 0
    {
        let mut seen = HashSet::new();
        let ids: Vec<&str> = shipped
            .iter()
            .flat_map(|s| &s.built_in_ids)
            .map(String::as_str)
            .filter(|id| seen.insert(*id))
            .take(4)
            .collect();
        let named = if ids.is_empty() {
            String::new()
        } else {
            format!(" ({})", ids.join(", "))
        };
        return Some(format!(
            "Every renderer the shipped scenes have is a Unity built-in: {renderers} renderer component{} across {} scene(s) — {entry} — reference {} built-in id(s){named} and 0 project materials, meshes or sprites.{entry_holds} Meanwhile the project holds {unbound_text}.",
            plural(renderers),
            shipped.len(),
            report.shipped_built_in_refs
        ));
    }

    None
}

/// Strong case only: at least [`PLACEHOLDER_REFUSAL_MIN_SPRITES`] sprites and
/// [`PLACEHOLDER_REFUSAL_SHARE`] of them placeholder-grade.
pub(crate) fn placeholder_art_refusal(
    report: &BuiltAsSpecifiedReport,
    art_direction: Option<&str>,
) -> Result<Option<String>, JsError> {
    let sprites = report.art_inventory.sprites;
    let placeholders = report.art_inventory.placeholder_sprites;
    if sprites < PLACEHOLDER_REFUSAL_MIN_SPRITES {
        return Ok(None);
    }
    #[allow(clippy::cast_precision_loss)] // counts of files
    if (placeholders as f64 / sprites as f64) < PLACEHOLDER_REFUSAL_SHARE {
        return Ok(None);
    }
    // A document that ASKS for flat, minimal or geometric art gets it.
    if let Some(direction) = art_direction
        && asks_for_flat_art(direction)?
    {
        return Ok(None);
    }
    let sample = first(&report.placeholder_sprite_paths, 4)
        .collect::<Vec<_>>()
        .join(", ");
    let bound = if report.bound_placeholder_sprites > 0 {
        format!(
            "{} of them are bound into the shipped scenes — the player sees those; replace them FIRST (the list above starts with them), and do not wire more placeholders into prefabs. ",
            report.bound_placeholder_sprites
        )
    } else {
        String::new()
    };
    Ok(Some(format!(
        "The project's art is placeholder art: {placeholders} of {sprites} sprite textures are flat \
shapes by their pixels ({PLACEHOLDER_GRADE_RULE}) — procedural placeholders, not drawn art \
(e.g. {sample}). {bound}A solid square is not a delivered game. Replace them with real art: unity_generate_sprite with provider \"local\" (the open-weights \
model on this machine) called with the SAME name and the SAME path as the placeholder file — that overwrites it and keeps \
its .meta GUID, so every binding survives and no bind call is needed; a new file beside the placeholder (e.g. <Name>_v2.png) \
leaves this count unchanged. Or a purchased \
package via unity_my_assets_cloud (search → download) and unity_import_asset_package — then bind the imported \
sprites where the placeholders are bound."
    )))
}
