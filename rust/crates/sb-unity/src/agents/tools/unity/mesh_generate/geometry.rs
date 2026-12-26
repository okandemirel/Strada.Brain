//! The mesh, the vector maths and the two analytic surfaces (rounded box, metaball field).

use super::organic::OrganicField;
use crate::agents::tools::unity::js_math;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

pub(super) fn vec3(x: f64, y: f64, z: f64) -> Vec3 {
    Vec3 { x, y, z }
}

#[derive(Debug, Default)]
pub(super) struct Mesh {
    pub vertices: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    /// 1-indexed vertex indices (OBJ convention).
    pub faces: Vec<[usize; 3]>,
}

pub(super) fn normalize(v: Vec3) -> Vec3 {
    let len = js_math::hypot(&[v.x, v.y, v.z]);
    // `|| 1`.
    let len = if len == 0.0 || len.is_nan() { 1.0 } else { len };
    vec3(v.x / len, v.y / len, v.z / len)
}

/// Cube-sphere projection.
fn spherify(x: f64, y: f64, z: f64) -> Vec3 {
    let x2 = x * x;
    let y2 = y * y;
    let z2 = z * z;
    vec3(
        x * (1.0 - y2 / 2.0 - z2 / 2.0 + (y2 * z2) / 3.0).sqrt(),
        y * (1.0 - x2 / 2.0 - z2 / 2.0 + (x2 * z2) / 3.0).sqrt(),
        z * (1.0 - x2 / 2.0 - y2 / 2.0 + (x2 * y2) / 3.0).sqrt(),
    )
}

/// A subdivided cube whose surface points are lerped toward their sphere projection.
pub(super) fn rounded_box(size: f64, subdivisions: f64, roundness: f64) -> Mesh {
    let half = size / 2.0;
    let n = sb_js::number::round(subdivisions).clamp(1.0, 12.0) as usize;
    let mut mesh = Mesh::default();
    let center = Vec3::default();

    // Each face: origin corner and two axis directions, walked as an (n+1)² grid.
    let faces = [
        (
            vec3(-half, -half, half),
            vec3(1.0, 0.0, 0.0),
            vec3(0.0, 1.0, 0.0),
        ), // +Z
        (
            vec3(half, -half, -half),
            vec3(-1.0, 0.0, 0.0),
            vec3(0.0, 1.0, 0.0),
        ), // -Z
        (
            vec3(half, -half, half),
            vec3(0.0, 0.0, -1.0),
            vec3(0.0, 1.0, 0.0),
        ), // +X
        (
            vec3(-half, -half, -half),
            vec3(0.0, 0.0, 1.0),
            vec3(0.0, 1.0, 0.0),
        ), // -X
        (
            vec3(-half, half, half),
            vec3(1.0, 0.0, 0.0),
            vec3(0.0, 0.0, -1.0),
        ), // +Y
        (
            vec3(-half, -half, -half),
            vec3(1.0, 0.0, 0.0),
            vec3(0.0, 0.0, 1.0),
        ), // -Y
    ];

    for (o, u, v) in faces {
        let base = mesh.vertices.len();
        for j in 0..=n {
            for i in 0..=n {
                let fu = (i as f64 / n as f64) * 2.0 - 1.0;
                let fv = (j as f64 / n as f64) * 2.0 - 1.0;
                let cube = vec3(
                    o.x + u.x * ((fu + 1.0) * half) + v.x * ((fv + 1.0) * half),
                    o.y + u.y * ((fu + 1.0) * half) + v.y * ((fv + 1.0) * half),
                    o.z + u.z * ((fu + 1.0) * half) + v.z * ((fv + 1.0) * half),
                );
                let norm = normalize(cube);
                let sph = spherify(norm.x, norm.y, norm.z);
                let rounded = vec3(
                    cube.x + (sph.x * half - cube.x) * roundness,
                    cube.y + (sph.y * half - cube.y) * roundness,
                    cube.z + (sph.z * half - cube.z) * roundness,
                );
                mesh.vertices.push(rounded);
                mesh.normals.push(normalize(vec3(
                    rounded.x - center.x,
                    rounded.y - center.y,
                    rounded.z - center.z,
                )));
            }
        }
        for j in 0..n {
            for i in 0..n {
                let a = base + j * (n + 1) + i;
                let b = a + 1;
                let c = a + (n + 1);
                let d = c + 1;
                mesh.faces.push([a + 1, b + 1, d + 1]);
                mesh.faces.push([a + 1, d + 1, c + 1]);
            }
        }
    }
    mesh
}

/// The Wyvill metaball potential of all `fields` at `p`: (1 − D²)² inside an ellipsoid.
pub(super) fn make_field(fields: &[OrganicField]) -> impl Fn(Vec3) -> f64 + '_ {
    move |p| {
        let mut sum = 0.0;
        for f in fields {
            let dx = (p.x - f.pos[0]) / f.radii[0];
            let dy = (p.y - f.pos[1]) / f.radii[1];
            let dz = (p.z - f.pos[2]) / f.radii[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 < 1.0 {
                let t = 1.0 - d2;
                sum += t * t;
            }
        }
        sum
    }
}

/// The outward surface normal: minus the gradient, by central differences.
pub(super) fn field_normal(field: &impl Fn(Vec3) -> f64, p: Vec3, h: f64) -> Vec3 {
    let gx = field(vec3(p.x + h, p.y, p.z)) - field(vec3(p.x - h, p.y, p.z));
    let gy = field(vec3(p.x, p.y + h, p.z)) - field(vec3(p.x, p.y - h, p.z));
    let gz = field(vec3(p.x, p.y, p.z + h)) - field(vec3(p.x, p.y, p.z - h));
    normalize(vec3(-gx, -gy, -gz))
}
