//! The OBJ text and the model importer's `.meta`.

use sb_js::number::to_fixed;
use sb_verify::agents::autonomy::asset_provenance::PROCEDURAL_MESH_HEADER;

use super::geometry::{Mesh, Vec3};

const MODEL_META: &str = include_str!("model.meta.txt");

fn triple(out: &mut String, tag: &str, v: &Vec3, digits: u32) {
    // Six and four digits are within `toFixed`'s range.
    let fixed = |n: f64| to_fixed(n, digits).unwrap_or_default();
    out.push_str(tag);
    for n in [v.x, v.y, v.z] {
        out.push(' ');
        out.push_str(&fixed(n));
    }
    out.push('\n');
}

pub(super) fn to_obj(mesh: &Mesh, object_name: &str) -> String {
    let mut out = format!("{PROCEDURAL_MESH_HEADER}\no {object_name}\n");
    for v in &mesh.vertices {
        triple(&mut out, "v", v, 6);
    }
    for n in &mesh.normals {
        triple(&mut out, "vn", n, 4);
    }
    out.push_str("s 1\n");
    for [a, b, c] in &mesh.faces {
        out.push_str(&format!("f {a}//{a} {b}//{b} {c}//{c}\n"));
    }
    out
}

pub(super) fn model_meta(guid: &str) -> String {
    MODEL_META.replace("{{0}}", guid)
}
