//! Metaball fields and marching tetrahedra: blended blobs.

use std::collections::HashMap;

use sb_js::number::to_fixed;

use super::geometry::{Mesh, Vec3, field_normal, make_field, vec3};

/// One blob of an organic build: an ellipsoid field centred at `pos`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrganicField {
    pub pos: [f64; 3],
    pub radii: [f64; 3],
}

/// `Math.min`, which a `NaN` wins.
pub(super) fn math_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

/// `Math.max`, which a `NaN` wins.
fn math_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

fn fixed(value: f64) -> String {
    // Five digits are within `toFixed`'s range.
    to_fixed(value, 5).unwrap_or_default()
}

struct Builder<'a, F: Fn(Vec3) -> f64> {
    mesh: Mesh,
    weld: HashMap<String, usize>,
    field: &'a F,
    /// The step of the normals' central differences.
    h: f64,
    iso: f64,
}

impl<F: Fn(Vec3) -> f64> Builder<'_, F> {
    fn add_vertex(&mut self, p: Vec3) -> usize {
        let key = format!("{},{},{}", fixed(p.x), fixed(p.y), fixed(p.z));
        if let Some(&existing) = self.weld.get(&key) {
            return existing;
        }
        let index = self.mesh.vertices.len() + 1; // OBJ is 1-indexed
        self.weld.insert(key, index);
        self.mesh.vertices.push(p);
        self.mesh.normals.push(field_normal(self.field, p, self.h));
        index
    }

    fn lerp_on_edge(&self, a: Vec3, va: f64, b: Vec3, vb: f64) -> Vec3 {
        let t = (self.iso - va) / (vb - va);
        vec3(
            a.x + (b.x - a.x) * t,
            a.y + (b.y - a.y) * t,
            a.z + (b.z - a.z) * t,
        )
    }

    fn vertex(&self, index: usize) -> Vec3 {
        // Every index came from `add_vertex`.
        self.mesh
            .vertices
            .get(index - 1)
            .copied()
            .unwrap_or_default()
    }

    /// Wound against the field gradient at the centroid: outward.
    fn emit_triangle(&mut self, ia: usize, ib: usize, ic: usize) {
        let (pa, pb, pc) = (self.vertex(ia), self.vertex(ib), self.vertex(ic));
        let ab = vec3(pb.x - pa.x, pb.y - pa.y, pb.z - pa.z);
        let ac = vec3(pc.x - pa.x, pc.y - pa.y, pc.z - pa.z);
        let cross = vec3(
            ab.y * ac.z - ab.z * ac.y,
            ab.z * ac.x - ab.x * ac.z,
            ab.x * ac.y - ab.y * ac.x,
        );
        let centroid = vec3(
            (pa.x + pb.x + pc.x) / 3.0,
            (pa.y + pb.y + pc.y) / 3.0,
            (pa.z + pb.z + pc.z) / 3.0,
        );
        let grad = field_normal(self.field, centroid, self.h);
        let dot = cross.x * grad.x + cross.y * grad.y + cross.z * grad.z;
        self.mesh.faces.push(if dot >= 0.0 {
            [ia, ib, ic]
        } else {
            [ia, ic, ib]
        });
    }
}

/// The six tetrahedra of a cube (corner indices 0..7, body diagonal 0→6).
const TETS: [[usize; 4]; 6] = [
    [0, 5, 1, 6],
    [0, 1, 2, 6],
    [0, 2, 3, 6],
    [0, 3, 7, 6],
    [0, 7, 4, 6],
    [0, 4, 5, 6],
];
const CORNERS: [[usize; 3]; 8] = [
    [0, 0, 0],
    [1, 0, 0],
    [1, 1, 0],
    [0, 1, 0],
    [0, 0, 1],
    [1, 0, 1],
    [1, 1, 1],
    [0, 1, 1],
];

pub(super) fn organic_mesh(fields: &[OrganicField], iso: f64, cell_size: f64) -> Mesh {
    let field = make_field(fields);

    // Bounding box of all ellipsoids, padded so the surface can close.
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for f in fields {
        let reach = math_max(math_max(f.radii[0], f.radii[1]), f.radii[2]);
        for ((low, high), &at) in min.iter_mut().zip(&mut max).zip(&f.pos) {
            *low = math_min(*low, at - reach * 1.4);
            *high = math_max(*high, at + reach * 1.4);
        }
    }
    let cells = |axis: usize| {
        math_min(
            96.0,
            math_max(4.0, ((max[axis] - min[axis]) / cell_size).ceil()),
        )
    };
    let (nx, ny, nz) = (cells(0), cells(1), cells(2));
    let step_x = (max[0] - min[0]) / nx;
    let step_y = (max[1] - min[1]) / ny;
    let step_z = (max[2] - min[2]) / nz;
    // A `NaN` count runs no loop.
    let (nx, ny, nz) = (nx as usize, ny as usize, nz as usize);
    let at = |i: usize, j: usize, k: usize| {
        vec3(
            min[0] + i as f64 * step_x,
            min[1] + j as f64 * step_y,
            min[2] + k as f64 * step_z,
        )
    };

    // Sample the field once per grid point.
    let mut grid = Vec::with_capacity((nx + 1) * (ny + 1) * (nz + 1));
    for k in 0..=nz {
        for j in 0..=ny {
            for i in 0..=nx {
                grid.push(field(at(i, j, k)));
            }
        }
    }
    let sample = |i: usize, j: usize, k: usize| {
        grid.get((k * (ny + 1) + j) * (nx + 1) + i)
            .copied()
            .unwrap_or_default()
    };

    let mut build = Builder {
        mesh: Mesh::default(),
        weld: HashMap::new(),
        field: &field,
        h: math_min(math_min(step_x, step_y), step_z) * 0.5,
        iso,
    };

    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                let pos = CORNERS.map(|[dx, dy, dz]| at(i + dx, j + dy, k + dz));
                let val = CORNERS.map(|[dx, dy, dz]| sample(i + dx, j + dy, k + dz));
                for tet in TETS {
                    march(&mut build, &pos, &val, tet);
                }
            }
        }
    }
    build.mesh
}

/// The surface through one tetrahedron.
fn march<F: Fn(Vec3) -> f64>(
    build: &mut Builder<'_, F>,
    pos: &[Vec3; 8],
    val: &[f64; 8],
    tet: [usize; 4],
) {
    // Every corner index is below 8.
    #[allow(clippy::indexing_slicing)]
    let corner = |i: usize| (pos[i], val[i]);
    let (inside, outside): (Vec<usize>, Vec<usize>) =
        tet.into_iter().partition(|&idx| corner(idx).1 >= build.iso);
    let cross = |build: &Builder<'_, F>, from: usize, to: usize| {
        let ((a, va), (b, vb)) = (corner(from), corner(to));
        build.lerp_on_edge(a, va, b, vb)
    };
    match (inside.as_slice(), outside.as_slice()) {
        (&[one], &[a, b, c]) | (&[a, b, c], &[one]) => {
            let p0 = cross(build, one, a);
            let p1 = cross(build, one, b);
            let p2 = cross(build, one, c);
            let (ia, ib, ic) = (
                build.add_vertex(p0),
                build.add_vertex(p1),
                build.add_vertex(p2),
            );
            build.emit_triangle(ia, ib, ic);
        }
        (&[i0, i1], &[o0, o1]) => {
            // Two inside, two outside: quad across the four crossing edges.
            let p0 = cross(build, i0, o0);
            let p1 = cross(build, i0, o1);
            let p2 = cross(build, i1, o0);
            let p3 = cross(build, i1, o1);
            let (a, b, c) = (
                build.add_vertex(p0),
                build.add_vertex(p2),
                build.add_vertex(p1),
            );
            build.emit_triangle(a, b, c);
            let (a, b, c) = (
                build.add_vertex(p1),
                build.add_vertex(p2),
                build.add_vertex(p3),
            );
            build.emit_triangle(a, b, c);
        }
        _ => {}
    }
}
