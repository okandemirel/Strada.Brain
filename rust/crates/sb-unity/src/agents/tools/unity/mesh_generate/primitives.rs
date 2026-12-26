//! Sphere, cylinder, cone and capsule.

use std::f64::consts::PI;

use super::geometry::{Mesh, normalize, vec3};
use crate::agents::tools::unity::js_math::{self, cos, sin};

/// `Math.max(lo, Math.min(hi, Math.round(value)))`.
fn tessellation(value: f64, lo: f64, hi: f64) -> usize {
    sb_js::number::round(value).clamp(lo, hi) as usize
}

/// The faces between each of `rings` rings of `seg + 1` vertices and the next.
fn join_rings(mesh: &mut Mesh, rings: usize, seg: usize) {
    for j in 0..rings {
        for i in 0..seg {
            let a = j * (seg + 1) + i;
            let b = a + 1;
            let c = a + (seg + 1);
            let d = c + 1;
            mesh.faces.push([a + 1, b + 1, d + 1]);
            mesh.faces.push([a + 1, d + 1, c + 1]);
        }
    }
}

/// The angle of step `i` of `seg` around a full turn.
fn turn(i: usize, seg: usize) -> f64 {
    (i as f64 / seg as f64) * PI * 2.0
}

pub(super) fn sphere(radius: f64, segments: f64, rings: f64) -> Mesh {
    let seg = tessellation(segments, 4.0, 64.0);
    let rng = tessellation(rings, 3.0, 48.0);
    let mut mesh = Mesh::default();

    for j in 0..=rng {
        let theta = (j as f64 / rng as f64) * PI;
        let sin_t = sin(theta);
        let cos_t = cos(theta);
        for i in 0..=seg {
            let phi = turn(i, seg);
            let n = vec3(sin_t * cos(phi), cos_t, sin_t * sin(phi));
            mesh.vertices
                .push(vec3(n.x * radius, n.y * radius, n.z * radius));
            mesh.normals.push(n);
        }
    }
    join_rings(&mut mesh, rng, seg);
    mesh
}

/// Sides and, when `capped`, caps, along Y, centred.
pub(super) fn cylinder(radius: f64, height: f64, segments: f64, capped: bool) -> Mesh {
    let seg = tessellation(segments, 3.0, 64.0);
    let half = height / 2.0;
    let mut mesh = Mesh::default();

    for i in 0..=seg {
        let phi = turn(i, seg);
        let (nx, nz) = (cos(phi), sin(phi));
        mesh.vertices.push(vec3(nx * radius, -half, nz * radius));
        mesh.normals.push(vec3(nx, 0.0, nz));
        mesh.vertices.push(vec3(nx * radius, half, nz * radius));
        mesh.normals.push(vec3(nx, 0.0, nz));
    }
    for i in 0..seg {
        let a = i * 2;
        mesh.faces.push([a + 1, a + 2, a + 4]);
        mesh.faces.push([a + 1, a + 4, a + 3]);
    }

    if capped {
        for sign in [1.0_f64, -1.0] {
            let center = mesh.vertices.len() + 1;
            mesh.vertices.push(vec3(0.0, sign * half, 0.0));
            mesh.normals.push(vec3(0.0, sign, 0.0));
            let ring_start = mesh.vertices.len();
            for i in 0..=seg {
                let phi = turn(i, seg);
                mesh.vertices
                    .push(vec3(cos(phi) * radius, sign * half, sin(phi) * radius));
                mesh.normals.push(vec3(0.0, sign, 0.0));
            }
            for i in 0..seg {
                let a = ring_start + i;
                mesh.faces.push(if sign > 0.0 {
                    [center, a + 1, a + 2]
                } else {
                    [center, a + 2, a + 1]
                });
            }
        }
    }
    mesh
}

/// Apex up, base centred.
pub(super) fn cone(radius: f64, height: f64, segments: f64) -> Mesh {
    let seg = tessellation(segments, 3.0, 64.0);
    let half = height / 2.0;
    let mut mesh = Mesh::default();
    let slope = radius / js_math::hypot(&[radius, height]);

    let apex = mesh.vertices.len() + 1;
    mesh.vertices.push(vec3(0.0, half, 0.0));
    mesh.normals.push(vec3(0.0, 1.0, 0.0));
    let ring_start = mesh.vertices.len();
    for i in 0..=seg {
        let phi = turn(i, seg);
        let (nx, nz) = (cos(phi), sin(phi));
        mesh.vertices.push(vec3(nx * radius, -half, nz * radius));
        mesh.normals.push(normalize(vec3(
            nx * (1.0 - slope),
            slope,
            nz * (1.0 - slope),
        )));
    }
    for i in 0..seg {
        mesh.faces
            .push([apex, ring_start + i + 1, ring_start + i + 2]);
    }
    // Base cap.
    let cap_center = mesh.vertices.len() + 1;
    mesh.vertices.push(vec3(0.0, -half, 0.0));
    mesh.normals.push(vec3(0.0, -1.0, 0.0));
    let cap_start = mesh.vertices.len();
    for i in 0..=seg {
        let phi = turn(i, seg);
        mesh.vertices
            .push(vec3(cos(phi) * radius, -half, sin(phi) * radius));
        mesh.normals.push(vec3(0.0, -1.0, 0.0));
    }
    for i in 0..seg {
        mesh.faces
            .push([cap_center, cap_start + i + 2, cap_start + i + 1]);
    }
    mesh
}

/// A cylinder with hemispherical caps.
pub(super) fn capsule(radius: f64, height: f64, segments: f64, rings: f64) -> Mesh {
    let seg = tessellation(segments, 4.0, 48.0);
    let rng = tessellation(rings, 2.0, 24.0);
    let cyl_half = (height / 2.0 - radius).max(0.0);
    let mut mesh = Mesh::default();

    // Full-latitude rings from one pole to the other; the cylinder section keeps latitude 0.
    let total = rng * 2 + 1;
    for j in 0..=total {
        let theta = (j as f64 / total as f64) * PI;
        let sin_t = sin(theta);
        let cos_t = cos(theta);
        let y = if cos_t >= 0.0 {
            cyl_half + radius * cos(theta.min(PI / 2.0))
        } else {
            -cyl_half - radius * cos(theta.max(PI / 2.0))
        };
        for i in 0..=seg {
            let phi = turn(i, seg);
            let n = vec3(sin_t * cos(phi), cos_t, sin_t * sin(phi));
            mesh.vertices.push(vec3(n.x * radius, y, n.z * radius));
            mesh.normals.push(n);
        }
    }
    join_rings(&mut mesh, total, seg);
    mesh
}
