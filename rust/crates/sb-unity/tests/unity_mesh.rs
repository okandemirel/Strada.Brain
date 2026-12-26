//! `mesh-generate.test.ts`, `shape-vocabulary.test.ts` and the mesh tool's case of
//! `goals/decomposer-game-rules.test.ts`.

#![allow(clippy::unwrap_used)]

#[path = "uni3_common/refusing.rs"]
mod refusing;
mod sprite_common;
mod uni3_common;

use std::rc::Rc;

use refusing::{Refusing, options, procedural_mesh};
use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolExecutionResult};
use sb_unity::agents::tools::unity::mesh_generate::{MESH_SHAPES, MeshGenerateTool};
use sprite_common::{Project, is_error, procedural_tool, said};
use uni3_common::execute;

const MESHES: &str = "Assets/Art/Generated/Meshes";

fn mesh(project: &Project, input: &str) -> ToolExecutionResult {
    execute(procedural_mesh(), input, project.context())
}

fn obj(project: &Project, name: &str) -> String {
    project.text(&format!("{MESHES}/{name}.obj"))
}

fn count(text: &str, prefix: &str) -> usize {
    text.split('\n').filter(|l| l.starts_with(prefix)).count()
}

fn vertices(text: &str) -> Vec<Vec<f64>> {
    text.split('\n')
        .filter(|l| l.starts_with("v "))
        .map(|l| l.split(' ').skip(1).map(|v| v.parse().unwrap()).collect())
        .collect()
}

fn highest(vertices: &[Vec<f64>]) -> f64 {
    vertices.iter().flatten().fold(f64::MIN, |a, &b| a.max(b))
}

fn guid_line(meta: &str) -> bool {
    meta.split('\n').any(|l| {
        l.strip_prefix("guid: ")
            .is_some_and(|g| g.chars().filter(char::is_ascii_hexdigit).count() == 32)
    })
}

// it: writes a valid OBJ and a model .meta under Assets/
#[test]
fn writes_a_valid_obj_and_a_model_meta() {
    let project = Project::new();
    assert!(!is_error(&mesh(
        &project,
        r#"{"name":"Bollard","shape":"capsule"}"#
    )));
    let text = obj(&project, "Bollard");
    assert!(count(&text, "v ") > 30);
    assert_eq!(count(&text, "vn "), count(&text, "v "));
    assert!(count(&text, "f ") > 30);
    let meta = project.text(&format!("{MESHES}/Bollard.obj.meta"));
    assert!(meta.contains("ModelImporter"));
    assert!(guid_line(&meta));
}

// it: every shape produces a well-formed mesh
#[test]
fn every_shape_produces_a_well_formed_mesh() {
    let project = Project::new();
    for shape in MESH_SHAPES {
        let extra = if shape == "organic" {
            r#","fields":[{"pos":[0,0,0],"radii":[0.3,0.3,0.3]},{"pos":[0.3,0.1,0],"radii":[0.2,0.2,0.2]}]"#
        } else {
            ""
        };
        let input = format!(r#"{{"name":"T_{shape}","shape":"{shape}","detail":8{extra}}}"#);
        assert!(!is_error(&mesh(&project, &input)), "{shape}");
        let text = obj(&project, &format!("T_{shape}"));
        assert!(count(&text, "v ") > 10, "{shape}");
        assert!(count(&text, "f ") > 8, "{shape}");
    }
}

// it: OBJ face indices stay inside the vertex range
#[test]
fn obj_face_indices_stay_inside_the_vertex_range() {
    let project = Project::new();
    mesh(
        &project,
        r#"{"name":"Idx","shape":"rounded-box","detail":6}"#,
    );
    let text = obj(&project, "Idx");
    let verts = count(&text, "v ");
    for line in text.split('\n').filter(|l| l.starts_with("f ")) {
        for reference in line.split(' ').skip(1) {
            let index: usize = reference.split("//").next().unwrap().parse().unwrap();
            assert!((1..=verts).contains(&index), "{line}");
        }
    }
}

// it: rounded-box roundness moves vertices from cube toward sphere
#[test]
fn roundness_moves_vertices_toward_a_sphere() {
    let project = Project::new();
    mesh(
        &project,
        r#"{"name":"Sharp","shape":"rounded-box","roundness":0,"detail":4}"#,
    );
    mesh(
        &project,
        r#"{"name":"Round","shape":"rounded-box","roundness":0.9,"detail":4}"#,
    );
    let sharp = highest(&vertices(&obj(&project, "Sharp")));
    let round = highest(&vertices(&obj(&project, "Round")));
    assert!(round < sharp + 1e-9);
}

// it: rejects bad names, bad shapes, and escapes
#[test]
fn rejects_bad_names_shapes_and_escapes() {
    let project = Project::new();
    for bad in ["../x", "a/b", "", "1no"] {
        let input = format!(r#"{{"name":"{bad}","shape":"sphere"}}"#);
        assert!(is_error(&mesh(&project, &input)), "{bad}");
    }
    assert!(is_error(&mesh(
        &project,
        r#"{"name":"Ok","shape":"torus"}"#
    )));
    assert!(is_error(&mesh(
        &project,
        r#"{"name":"Ok","shape":"sphere","path":"Elsewhere"}"#
    )));
}

// it: honours read-only mode
#[test]
fn mesh_honours_read_only_mode() {
    let project = Project::new();
    let mut context = project.context();
    context.read_only = true;
    let r = execute(
        procedural_mesh(),
        r#"{"name":"Signpost","shape":"rounded-box"}"#,
        context,
    );
    assert!(is_error(&r));
}

// it: organic: fuses metaball fields into one smooth closed mesh
#[test]
fn organic_fuses_fields_into_one_mesh() {
    let project = Project::new();
    let input = r#"{"name":"CactusOrganic","shape":"organic","fields":[
        {"pos":[0,0.42,0],"radii":[0.15,0.44,0.15]},
        {"pos":[-0.19,0.47,0],"radii":[0.13,0.08,0.08]},
        {"pos":[-0.29,0.63,0],"radii":[0.08,0.17,0.08]},
        {"pos":[0.18,0.33,0],"radii":[0.12,0.08,0.08]},
        {"pos":[0,0.87,0],"radii":[0.09,0.06,0.09]}]}"#;
    assert!(!is_error(&mesh(&project, input)));
    let text = obj(&project, "CactusOrganic");
    assert!(count(&text, "v ") > 200);
    assert_eq!(count(&text, "vn "), count(&text, "v "));
    assert!(count(&text, "f ") > 200);
}

// it: organic: keeps vertices inside the padded field bounding box
#[test]
fn organic_keeps_vertices_inside_the_padded_box() {
    let project = Project::new();
    mesh(
        &project,
        r#"{"name":"Blobs","shape":"organic","fields":[{"pos":[0,0,0],"radii":[0.2,0.2,0.2]},{"pos":[0.25,0,0],"radii":[0.15,0.15,0.15]}]}"#,
    );
    for v in vertices(&obj(&project, "Blobs")) {
        assert!((-0.5..=0.75).contains(&v[0]), "{v:?}");
        assert!((-0.5..=0.5).contains(&v[1]), "{v:?}");
        assert!((-0.5..=0.5).contains(&v[2]), "{v:?}");
    }
}

// it: organic: rejects missing fields, bad field shape, and empty surfaces
#[test]
fn organic_rejects_missing_and_bad_fields() {
    let project = Project::new();
    assert!(is_error(&mesh(
        &project,
        r#"{"name":"NoF","shape":"organic"}"#
    )));
    assert!(is_error(&mesh(
        &project,
        r#"{"name":"BadF","shape":"organic","fields":[{"pos":[0,0],"radii":[1,1,1]}]}"#
    )));
    let empty = mesh(
        &project,
        r#"{"name":"Far","shape":"organic","iso":0.9,"fields":[{"pos":[0,0,0],"radii":[0.01,0.01,0.01]},{"pos":[5,5,5],"radii":[0.01,0.01,0.01]}]}"#,
    );
    if is_error(&empty) {
        assert!(said(&empty).contains("no surface"));
    }
}

// ---- a failed lift does not degrade existing art ---------------------------------------------------
const OBJ: &str = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";

/// A tool whose local image-to-3D is installed and always fails.
fn failing_local() -> MeshGenerateTool {
    let mut options = options(true, Some(Rc::new(Refusing)));
    options.spec_for = Some(Rc::new(|_, _| {
        sb_unity::assets_local::model_catalog::get_model_spec("triposr").cloned()
    }));
    MeshGenerateTool::new(options)
}

fn with_hero(bytes: &str) -> (Project, String) {
    let project = Project::new();
    project.mkdir(MESHES);
    let target = format!("{MESHES}/Hero.obj");
    project.put(&target, bytes);
    (project, target)
}

// it: keeps a usable mesh and says so instead of writing a placeholder over it
#[test]
fn a_failed_lift_keeps_a_usable_mesh() {
    let (project, target) = with_hero(OBJ);
    let r = execute(
        failing_local(),
        r#"{"name":"Hero","shape":"sphere"}"#,
        project.context(),
    );
    assert!(is_error(&r));
    assert!(said(&r).contains("was KEPT"), "{}", said(&r));
    assert_eq!(project.text(&target), OBJ);
}

// it: still falls back when there is nothing to lose, and still replaces on a DELIBERATE request
#[test]
fn a_failed_lift_still_falls_back_or_replaces_on_request() {
    let project = Project::new();
    project.mkdir(MESHES);
    let fresh = execute(
        failing_local(),
        r#"{"name":"Newcomer","shape":"sphere"}"#,
        project.context(),
    );
    assert!(!is_error(&fresh));
    assert!(said(&fresh).contains("PLACEHOLDER"));
    let target = format!("{MESHES}/Hero.obj");
    project.put(&target, OBJ);
    let asked = execute(
        failing_local(),
        r#"{"name":"Hero","shape":"sphere","provider":"procedural","acceptPlaceholder":true}"#,
        project.context(),
    );
    assert!(!is_error(&asked));
    assert_ne!(project.text(&target), OBJ);
}

// it: keeps existing art when there is no local model at all (Codex 2026-09-13 AF#10)
#[test]
fn existing_art_is_kept_with_no_local_model() {
    let (project, target) = with_hero(OBJ);
    let r = mesh(&project, r#"{"name":"Hero","shape":"sphere"}"#);
    assert!(is_error(&r));
    assert!(said(&r).contains("was KEPT"));
    assert_eq!(project.text(&target), OBJ);
    assert!(!is_error(&mesh(
        &project,
        r#"{"name":"Newcomer2","shape":"sphere"}"#
    )));
    let accepted = mesh(
        &project,
        r#"{"name":"Hero","shape":"sphere","acceptPlaceholder":true}"#,
    );
    assert!(!is_error(&accepted));
    assert_ne!(project.text(&target), OBJ);
    project.put(&target, OBJ);
    let asked = mesh(
        &project,
        r#"{"name":"Hero","shape":"sphere","provider":"procedural","acceptPlaceholder":true}"#,
    );
    assert!(!is_error(&asked));
    assert_ne!(project.text(&target), OBJ);
}

// it: does not treat unusable bytes as art worth keeping
#[test]
fn unusable_bytes_are_not_art() {
    let (project, _) = with_hero("NOT AN OBJ AT ALL");
    let r = execute(
        failing_local(),
        r#"{"name":"Hero","shape":"sphere"}"#,
        project.context(),
    );
    assert!(!is_error(&r));
    assert!(said(&r).contains("PLACEHOLDER"));
}

// it: globalScale and addCollider set in the Inspector survive a re-generation
#[test]
fn an_authored_model_importer_survives_a_regeneration() {
    let project = Project::new();
    let meta = format!("{MESHES}/Crate.obj.meta");
    mesh(&project, r#"{"name":"Crate","shape":"rounded-box"}"#);
    let first = project.text(&meta);
    assert!(first.contains("globalScale: 1"));
    let authored = first
        .replacen("globalScale: 1", "globalScale: 0.01", 1)
        .replacen("addCollider: 0", "addCollider: 1", 1);
    project.put(&meta, &authored);
    let r = mesh(
        &project,
        r#"{"name":"Crate","shape":"sphere","provider":"procedural","acceptPlaceholder":true}"#,
    );
    assert!(!is_error(&r));
    assert_eq!(project.text(&meta), authored);
}

// it: guard: a TextureImporter meta on a mesh path is replaced by the model template, guid kept
#[test]
fn a_texture_importer_meta_is_replaced_and_its_guid_kept() {
    let project = Project::new();
    project.mkdir(MESHES);
    let path = format!("{MESHES}/Crate.obj.meta");
    let guid = "fedcbafedcbafedcbafedcbafedcba98";
    project.put(
        &path,
        format!("fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  textureType: 8\n"),
    );
    mesh(&project, r#"{"name":"Crate","shape":"rounded-box"}"#);
    let meta = project.text(&path);
    assert!(meta.contains(&format!("guid: {guid}")));
    assert!(meta.contains("ModelImporter:"));
    assert!(!meta.contains("TextureImporter"));
}

// ---- the two generators forgive each other's vocabulary --------------------------------------------
fn sprite(project: &Project, input: &str) -> ToolExecutionResult {
    execute(procedural_tool(), input, project.context())
}

// it: sprite: a mesh shape is drawn as its flat equivalent and says so
#[test]
fn a_mesh_shape_is_drawn_as_its_flat_equivalent() {
    let project = Project::new();
    let r = sprite(&project, r#"{"name":"Swatch","shape":"rounded-box"}"#);
    assert!(!is_error(&r));
    assert!(said(&r).contains(r#"drawn as sprite shape "rounded""#));
    assert!(said(&r).contains("unity_generate_mesh"));
    assert!(project.exists("Assets/Art/Generated/Swatch.png"));
}

// it: sprite: a shape known to neither names the other tool
#[test]
fn an_unknown_sprite_shape_names_the_mesh_tool() {
    let r = sprite(
        &Project::new(),
        r#"{"name":"Swatch","shape":"dodecahedron"}"#,
    );
    assert!(is_error(&r));
    assert!(said(&r).contains("unity_generate_mesh"));
    assert!(said(&r).contains("square, rounded, circle"));
}

// it: mesh: a sprite shape is built as its nearest solid and says so
#[test]
fn a_sprite_shape_is_built_as_its_nearest_solid() {
    let project = Project::new();
    let r = mesh(&project, r#"{"name":"Swatch","shape":"circle"}"#);
    assert!(!is_error(&r));
    assert!(said(&r).contains(r#"built as mesh shape "sphere""#));
    assert!(said(&r).contains("unity_generate_sprite"));
    assert!(project.exists(&format!("{MESHES}/Swatch.obj")));
}

// it: mesh: a shape known to neither names the other tool
#[test]
fn an_unknown_mesh_shape_names_the_sprite_tool() {
    let r = mesh(&Project::new(), r#"{"name":"Swatch","shape":"hexagon"}"#);
    assert!(is_error(&r));
    assert!(said(&r).contains("unity_generate_sprite"));
}

// it: a native shape carries no note
#[test]
fn a_native_shape_carries_no_note() {
    let r = sprite(&Project::new(), r#"{"name":"Swatch","shape":"circle"}"#);
    assert!(!said(&r).contains("Note:"));
}

// it: the mesh tool says a project of primitives is refused at delivery
#[test]
fn the_mesh_tool_says_primitives_are_refused_at_delivery() {
    let description = MeshGenerateTool::default().description();
    assert!(
        description.contains("delivery refuses a project whose models are nearly all primitives")
    );
    assert!(description.contains("unless the design asks for such shapes"));
}
