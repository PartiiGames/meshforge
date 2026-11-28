//! Evaluation helpers for skin weights (design §6.2): posing with linear
//! blend skinning on `u8`-quantised weights, closed-shell volume, limb
//! cross-sections, dominant-bone flips and weight gradients.
//!
//! These are for tests, benches and the W5 evaluation; nothing in the
//! weights pipeline depends on them. Poses are given as posed world matrices
//! per joint, so a test pose ([`fk`]) and a sampled glTF clip plug in the same
//! way.

use super::post::{quantize_u8_255, Influences4};
use crate::math::{
    cross, dot, length, mat4_inverse, mat4_mul, mat4_transform_point, sub, Mat4, Point3, Vec3,
    MAT4_IDENTITY,
};
use crate::skin::Skeleton;

/// Rotation matrix about unit `axis` by `angle` radians (column-major).
pub fn rotation(axis: Vec3, angle: f32) -> Mat4 {
    let l = length(axis).max(1e-20);
    let [x, y, z] = axis.map(|c| c / l);
    let (s, c) = angle.sin_cos();
    let t = 1.0 - c;
    [
        t * x * x + c,
        t * x * y + s * z,
        t * x * z - s * y,
        0.0,
        t * x * y - s * z,
        t * y * y + c,
        t * y * z + s * x,
        0.0,
        t * x * z + s * y,
        t * y * z - s * x,
        t * z * z + c,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ]
}

/// Forward kinematics: posed world matrices when joint `j` is rotated by
/// `local[j]` (in its own bind frame, about its own origin) on top of the
/// bind pose. `None` keeps the bind pose of that joint relative to its parent.
pub fn fk(skel: &Skeleton, local: &[Option<Mat4>]) -> Vec<Mat4> {
    let n = skel.bones.len();
    let mut world: Vec<Mat4> = Vec::with_capacity(n);
    for j in 0..n {
        let lb = skel.local_bind(j).unwrap_or(MAT4_IDENTITY);
        let lr = local.get(j).copied().flatten().unwrap_or(MAT4_IDENTITY);
        let l = mat4_mul(&lb, &lr);
        let w = match skel.bones[j].parent {
            Some(p) if (p as usize) < j => mat4_mul(&world[p as usize], &l),
            _ => l,
        };
        world.push(w);
    }
    world
}

/// World rotation about the world-space `axis` through joint `j`, expressed
/// as the local rotation [`fk`] wants (bind frames may be rotated).
pub fn local_rotation_for_world_axis(skel: &Skeleton, j: usize, axis: Vec3, angle: f32) -> Mat4 {
    let b = &skel.bones[j].bind;
    // Bind rotation part only.
    let mut r = *b;
    r[12] = 0.0;
    r[13] = 0.0;
    r[14] = 0.0;
    let ri = mat4_inverse(&r).unwrap_or(MAT4_IDENTITY);
    let a = crate::math::mat4_transform_vector(&ri, axis);
    rotation(a, angle)
}

/// Linear blend skinning with `u8`-quantised weights (as shipped):
/// `p' = Σ w_j · posed_j · bind_j⁻¹ · p`.
pub fn skin_lbs(
    positions: &[Point3],
    weights: &[Influences4],
    skel: &Skeleton,
    posed: &[Mat4],
) -> Vec<Point3> {
    let skin: Vec<Mat4> = (0..skel.bones.len())
        .map(|j| {
            let inv = skel.inverse_bind(j).unwrap_or(MAT4_IDENTITY);
            mat4_mul(&posed[j], &inv)
        })
        .collect();
    positions
        .iter()
        .zip(weights)
        .map(|(&p, (j, w))| {
            let q = quantize_u8_255(w);
            let mut out = [0f32; 3];
            for k in 0..4 {
                if q[k] == 0 {
                    continue;
                }
                let m = skin.get(j[k] as usize).unwrap_or(&MAT4_IDENTITY);
                let t = mat4_transform_point(m, p);
                let f = q[k] as f32 / 255.0;
                for c in 0..3 {
                    out[c] += f * t[c];
                }
            }
            out
        })
        .collect()
}

/// Signed volume of a closed, consistently wound triangle mesh.
pub fn volume(positions: &[Point3], tris: &[[u32; 3]]) -> f64 {
    let mut v = 0f64;
    for t in tris {
        let [a, b, c] = t.map(|i| positions[i as usize].map(|x| x as f64));
        v += a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0]);
    }
    v / 6.0
}

/// Area enclosed by the section of a closed, consistently wound mesh with
/// the plane through `origin` with normal `normal`, counting only section
/// segments within `radius` of `origin` (to isolate one limb). Segment
/// directions follow the winding, so no loop ordering is needed: the area is
/// `|Σ (a × b) · n| / 2` over segments `a → b` relative to `origin`.
pub fn cross_section_area(
    positions: &[Point3],
    tris: &[[u32; 3]],
    origin: Point3,
    normal: Vec3,
    radius: f32,
) -> f64 {
    let nl = length(normal).max(1e-20);
    let n = normal.map(|c| c / nl);
    let mut sum = 0f64;
    for t in tris {
        let p = t.map(|i| sub(positions[i as usize], origin));
        let d = p.map(|q| dot(q, n));
        // Segment from the crossing where the winding enters the positive
        // side to the one where it leaves: neighbours traverse their shared
        // edge in opposite directions, so segments chain head to tail.
        let mut enter: Option<Point3> = None;
        let mut leave: Option<Point3> = None;
        for e in 0..3 {
            let (i, j) = (e, (e + 1) % 3);
            if (d[i] >= 0.0) != (d[j] >= 0.0) {
                let s = d[i] / (d[i] - d[j]);
                let q = [
                    p[i][0] + s * (p[j][0] - p[i][0]),
                    p[i][1] + s * (p[j][1] - p[i][1]),
                    p[i][2] + s * (p[j][2] - p[i][2]),
                ];
                if d[j] >= 0.0 {
                    enter = Some(q);
                } else {
                    leave = Some(q);
                }
            }
        }
        let (Some(a), Some(b)) = (enter, leave) else {
            continue;
        };
        let pts = [a, b];
        if length(pts[0]) > radius || length(pts[1]) > radius {
            continue;
        }
        let c = cross(pts[0], pts[1]);
        sum += dot(c, n) as f64;
    }
    0.5 * sum.abs()
}

/// Dominant (largest-weight) joint of each row; near ties (within 1e-3)
/// go to the lower joint index, so exact 50/50 rows are not float noise.
pub fn dominant(weights: &[Influences4]) -> Vec<u16> {
    weights
        .iter()
        .map(|(j, w)| {
            let mut best = 0;
            for k in 1..4 {
                if w[k] > w[best] + 1e-3 || (w[k] > w[best] - 1e-3 && j[k] < j[best] && w[k] > 0.0)
                {
                    best = k;
                }
            }
            j[best]
        })
        .collect()
}

/// Vertices where walking once around the one-ring the dominant joint
/// changes more than twice (a clean boundary crosses twice; design §6.2).
/// Note that a point where three bone regions meet also counts, so a body
/// with many bones has a floor of such vertices; [`dominant_islands`] is the
/// salt-and-pepper measure. Boundary and non-manifold vertices are skipped.
pub fn dominant_flip_vertices(n: usize, tris: &[[u32; 3]], weights: &[Influences4]) -> usize {
    dominant_flip_mask(n, tris, weights)
        .iter()
        .filter(|&&b| b)
        .count()
}

/// Per vertex: does the dominant joint change more than twice around its
/// one-ring (see [`dominant_flip_vertices`])?
pub fn dominant_flip_mask(n: usize, tris: &[[u32; 3]], weights: &[Influences4]) -> Vec<bool> {
    let dom = dominant(weights);
    // Opposite edges of each vertex.
    let mut ring: Vec<Vec<(u32, u32)>> = vec![Vec::new(); n];
    for t in tris {
        for k in 0..3 {
            ring[t[k] as usize].push((t[(k + 1) % 3], t[(k + 2) % 3]));
        }
    }
    let mut out = vec![false; n];
    for v in 0..n {
        let edges = &ring[v];
        if edges.len() < 3 {
            continue;
        }
        // Chain a → b → … around the vertex.
        let mut order = Vec::with_capacity(edges.len());
        let mut cur = edges[0];
        order.push(cur.0);
        let mut ok = true;
        for _ in 1..edges.len() {
            match edges.iter().find(|e| e.0 == cur.1) {
                Some(&e) => {
                    order.push(e.0);
                    cur = e;
                }
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok || cur.1 != edges[0].0 {
            continue;
        }
        let m = order.len();
        let changes = (0..m)
            .filter(|&i| dom[order[i] as usize] != dom[order[(i + 1) % m] as usize])
            .count();
        out[v] = changes > 2;
    }
    out
}

/// Islands of one dominant joint with fewer than 3 vertices (connected
/// through edges whose ends share the dominant joint): salt-and-pepper
/// weights. Vertices no triangle uses are ignored.
pub fn dominant_islands(n: usize, tris: &[[u32; 3]], weights: &[Influences4]) -> usize {
    let dom = dominant(weights);
    let mut parent: Vec<u32> = (0..n as u32).collect();
    fn find(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            let g = p[p[x as usize] as usize];
            p[x as usize] = g;
            x = g;
        }
        x
    }
    let mut used = vec![false; n];
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            used[a as usize] = true;
            if dom[a as usize] == dom[b as usize] {
                let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
                if ra != rb {
                    parent[ra.max(rb) as usize] = ra.min(rb);
                }
            }
        }
    }
    let mut size = vec![0u32; n];
    for v in 0..n {
        if used[v] {
            let r = find(&mut parent, v as u32);
            size[r as usize] += 1;
        }
    }
    size.iter().filter(|&&c| c > 0 && c < 3).count()
}

/// Largest and 99th-percentile per-triangle weight gradient `|∇w_j| · L_j`
/// (dimensionless), where `bone_len[j]` is joint `j`'s bone length (joints
/// with length 0 are skipped).
pub fn weight_gradient(
    positions: &[Point3],
    tris: &[[u32; 3]],
    weights: &[Influences4],
    bone_len: &[f32],
) -> (f32, f32) {
    let mut g: Vec<f32> = Vec::with_capacity(tris.len());
    let w_of = |v: u32, j: u16| -> f32 {
        let (js, ws) = &weights[v as usize];
        (0..4).filter(|&k| js[k] == j).map(|k| ws[k]).sum()
    };
    for t in tris {
        let p = t.map(|i| positions[i as usize]);
        let e1 = sub(p[1], p[0]);
        let e2 = sub(p[2], p[0]);
        let nrm = cross(e1, e2);
        let a2 = dot(nrm, nrm);
        if a2 <= 0.0 {
            continue;
        }
        let mut joints: Vec<u16> = Vec::with_capacity(12);
        for &v in t {
            for k in 0..4 {
                let (js, ws) = &weights[v as usize];
                if ws[k] > 0.0 && !joints.contains(&js[k]) {
                    joints.push(js[k]);
                }
            }
        }
        let mut worst = 0f32;
        for &j in &joints {
            let l = bone_len.get(j as usize).copied().unwrap_or(0.0);
            if l <= 0.0 {
                continue;
            }
            let w = t.map(|v| w_of(v, j));
            // ∇w = ((w1 − w0)·(e2 × n) + (w2 − w0)·(n × e1)) / |n|².
            let d1 = w[1] - w[0];
            let d2 = w[2] - w[0];
            let grad = sub(
                cross(nrm, e2).map(|c| -c * d1),
                cross(nrm, e1).map(|c| -c * d2),
            )
            .map(|c| c / a2);
            worst = worst.max(length(grad) * l);
        }
        g.push(worst);
    }
    if g.is_empty() {
        return (0.0, 0.0);
    }
    g.sort_by(f32::total_cmp);
    (g[g.len() - 1], g[(g.len() * 99) / 100])
}

/// Bone length per joint: distance to its farthest child joint, or to its
/// parent for leaves.
pub fn bone_lengths(skel: &Skeleton) -> Vec<f32> {
    let pos: Vec<Point3> = skel
        .bones
        .iter()
        .map(|b| [b.bind[12], b.bind[13], b.bind[14]])
        .collect();
    let mut len = vec![0f32; pos.len()];
    for (i, b) in skel.bones.iter().enumerate() {
        if let Some(p) = b.parent {
            let d = length(sub(pos[i], pos[p as usize]));
            len[p as usize] = len[p as usize].max(d);
        }
    }
    for (i, b) in skel.bones.iter().enumerate() {
        if len[i] == 0.0 {
            if let Some(p) = b.parent {
                len[i] = length(sub(pos[i], pos[p as usize]));
            }
        }
    }
    len
}

/// Outward displacement beyond the rest surface: for each vertex in `mask`,
/// how far its posed position lies outside the rest radius around the axis
/// `a → b` of the moved limb, measured in that limb's posed frame. Returns
/// `(max, 95th percentile)` of `max(0, r_posed − r_rest)` over the masked
/// vertices. Used for the garment-free shoulder balloon: rest radius around
/// the upper-arm axis vs posed radius around the posed axis.
pub fn radial_excess(
    rest: &[Point3],
    posed: &[Point3],
    mask: &[bool],
    rest_axis: (Point3, Point3),
    posed_axis: (Point3, Point3),
) -> (f32, f32) {
    let radius = |p: Point3, (a, b): (Point3, Point3)| -> f32 {
        let (_, d2) = super::skeleton_roles::seg_closest(a, b, p);
        d2.sqrt()
    };
    let mut ex: Vec<f32> = rest
        .iter()
        .zip(posed)
        .zip(mask)
        .filter(|(_, &m)| m)
        .map(|((&r, &p), _)| (radius(p, posed_axis) - radius(r, rest_axis)).max(0.0))
        .collect();
    if ex.is_empty() {
        return (0.0, 0.0);
    }
    ex.sort_by(f32::total_cmp);
    (ex[ex.len() - 1], ex[(ex.len() * 95) / 100])
}

/// Distance from `p` to the polyline `chain`.
pub fn polyline_distance(chain: &[Point3], p: Point3) -> f32 {
    if chain.len() == 1 {
        return length(sub(p, chain[0]));
    }
    chain
        .windows(2)
        .map(|w| super::skeleton_roles::seg_closest(w[0], w[1], p).1)
        .fold(f32::INFINITY, f32::min)
        .sqrt()
}

/// Thickness kept at a bend: for each vertex in `mask`, its posed distance
/// to the posed joint polyline over its rest distance to the rest polyline.
/// Returns `(min, mean)`. A vertex blended 50/50 across a 90°
/// hinge under LBS scores cos 45° ≈ 0.71; a rigid vertex scores 1. Unlike a
/// planar section it is not confused by the self-intersecting inner fold.
pub fn radius_ratio(
    rest: &[Point3],
    posed: &[Point3],
    mask: &[bool],
    rest_chain: &[Point3],
    posed_chain: &[Point3],
) -> (f32, f32) {
    let r: Vec<f32> = rest
        .iter()
        .zip(posed)
        .zip(mask)
        .filter(|(_, &m)| m)
        .filter_map(|((&a, &b), _)| {
            let d0 = polyline_distance(rest_chain, a);
            (d0 > 0.0).then(|| polyline_distance(posed_chain, b) / d0)
        })
        .collect();
    if r.is_empty() {
        return (1.0, 1.0);
    }
    let mean = r.iter().sum::<f32>() / r.len() as f32;
    let min = r.iter().copied().fold(f32::INFINITY, f32::min);
    (min, mean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_quarter_turn() {
        let r = rotation([0.0, 0.0, 1.0], std::f32::consts::FRAC_PI_2);
        let p = mat4_transform_point(&r, [1.0, 0.0, 0.0]);
        assert!((p[0]).abs() < 1e-6 && (p[1] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn cube_volume_and_section() {
        let m = crate::Mesh::cube(2.0).to_tri_mesh();
        let tris: Vec<[u32; 3]> = m
            .indices
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect();
        assert!((volume(&m.positions, &tris).abs() - 8.0).abs() < 1e-5);
        let a = cross_section_area(&m.positions, &tris, [0.0, 0.0, 0.1], [0.0, 0.0, 1.0], 10.0);
        assert!((a - 4.0).abs() < 1e-4, "{a}");
    }
}
