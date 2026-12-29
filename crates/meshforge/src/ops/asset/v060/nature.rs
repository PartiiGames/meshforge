//! Seeded low-poly tree and rock. The `seed` picks the variation; the same
//! seed always builds the same mesh (a small integer hash, plain `f32`).

use super::buildings::STONE;
use super::{err, size_of, AssetKind, AssetMaterial, AssetParams, AssetShape, Builder};
use crate::ops::ShapeError;
use std::f32::consts::TAU;

const BARK: AssetMaterial = AssetMaterial {
    name: "bark",
    color: [0.3, 0.18, 0.1, 1.0],
    metallic: 0.0,
    roughness: 0.9,
    emissive: None,
};
const LEAVES: AssetMaterial = AssetMaterial {
    name: "leaves",
    color: [0.16, 0.42, 0.12, 1.0],
    metallic: 0.0,
    roughness: 0.8,
    emissive: None,
};

type P3 = [f32; 3];

/// SplitMix64: a tiny deterministic generator.
struct Rng(u64);

impl Rng {
    fn new(seed: u32, salt: u64) -> Self {
        Rng(u64::from(seed) ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }
    /// Uniform in `[0, 1)`.
    fn unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 40) as f32 / (1u64 << 24) as f32
    }
    /// Uniform in `[a, b)`.
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.unit()
    }
}

/// A unit icosphere: the icosahedron, its triangles split `detail` times.
fn icosphere(detail: u32) -> (Vec<P3>, Vec<[u32; 3]>) {
    let t = (1.0 + 5f32.sqrt()) / 2.0;
    let mut v: Vec<P3> = vec![
        [-1.0, t, 0.0],
        [1.0, t, 0.0],
        [-1.0, -t, 0.0],
        [1.0, -t, 0.0],
        [0.0, -1.0, t],
        [0.0, 1.0, t],
        [0.0, -1.0, -t],
        [0.0, 1.0, -t],
        [t, 0.0, -1.0],
        [t, 0.0, 1.0],
        [-t, 0.0, -1.0],
        [-t, 0.0, 1.0],
    ];
    let unit = |p: P3| {
        let l = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        [p[0] / l, p[1] / l, p[2] / l]
    };
    for p in &mut v {
        *p = unit(*p);
    }
    let mut f: Vec<[u32; 3]> = vec![
        [0, 11, 5],
        [0, 5, 1],
        [0, 1, 7],
        [0, 7, 10],
        [0, 10, 11],
        [1, 5, 9],
        [5, 11, 4],
        [11, 10, 2],
        [10, 7, 6],
        [7, 1, 8],
        [3, 9, 4],
        [3, 4, 2],
        [3, 2, 6],
        [3, 6, 8],
        [3, 8, 9],
        [4, 9, 5],
        [2, 4, 11],
        [6, 2, 10],
        [8, 6, 7],
        [9, 8, 1],
    ];
    for _ in 0..detail {
        let mut mid = std::collections::BTreeMap::new();
        let mut next = Vec::with_capacity(f.len() * 4);
        for t in &f {
            let mut m = [0u32; 3];
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                let key = (a.min(b), a.max(b));
                m[k] = *mid.entry(key).or_insert_with(|| {
                    let (pa, pb) = (v[a as usize], v[b as usize]);
                    v.push(unit([pa[0] + pb[0], pa[1] + pb[1], pa[2] + pb[2]]));
                    (v.len() - 1) as u32
                });
            }
            next.push([t[0], m[0], m[2]]);
            next.push([t[1], m[1], m[0]]);
            next.push([t[2], m[2], m[1]]);
            next.push(m);
        }
        f = next;
    }
    (v, f)
}

/// A lumpy closed blob: an icosphere with each vertex pushed out by
/// `1 ± jitter` (star-shaped about its centre, so it never folds),
/// scaled by `r` and moved to `c`; points below `floor` (if any) are
/// lifted onto it.
fn blob(
    b: &mut Builder,
    rng: &mut Rng,
    c: P3,
    r: P3,
    detail: u32,
    jitter: f32,
    floor: Option<f32>,
) {
    let (v, f) = icosphere(detail);
    let pts: Vec<P3> = v
        .iter()
        .map(|p| {
            let k = 1.0 + rng.range(-jitter, jitter);
            let mut q = [
                c[0] + p[0] * r[0] * k,
                c[1] + p[1] * r[1] * k,
                c[2] + p[2] * r[2] * k,
            ];
            if let Some(y) = floor {
                q[1] = q[1].max(y);
            }
            q
        })
        .collect();
    let faces: Vec<&[u32]> = f.iter().map(|t| t.as_slice()).collect();
    b.solid(&pts, &faces);
}

/// A low-poly cone: an `n`-gon base at `y0` (radius `r`, each corner
/// jittered, turned by `turn`) and an apex at `y1`.
fn cone(b: &mut Builder, rng: &mut Rng, r: f32, y0: f32, y1: f32, n: u32, turn: f32) {
    let mut pts: Vec<P3> = (0..n)
        .map(|i| {
            let t = turn + TAU * i as f32 / n as f32;
            let k = r * rng.range(0.85, 1.0);
            [k * t.sin(), y0, k * t.cos()]
        })
        .collect();
    pts.push([0.0, y1, 0.0]);
    let mut faces: Vec<Vec<u32>> = vec![(0..n).rev().collect()];
    for i in 0..n {
        faces.push(vec![i, (i + 1) % n, n]);
    }
    let refs: Vec<&[u32]> = faces.iter().map(|f| f.as_slice()).collect();
    b.solid(&pts, &refs);
}

fn seed_of(p: &AssetParams) -> u32 {
    p.seed.unwrap_or(0)
}

/// Tree: a tapered trunk and low-poly foliage, scaled to fill the size.
/// `round` (default): a lumpy crown on top and `crowns - 1` smaller ones
/// around it, each held by a branch from the trunk. `cone`: a pine of
/// `crowns` stacked cones. Tags: `trunk`, `branches` (round), `leaves`.
pub(crate) fn tree(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let size = size_of(AssetKind::Tree, p);
    let shape = p.shape.unwrap_or(AssetShape::Round);
    if !matches!(shape, AssetShape::Round | AssetShape::Cone) {
        return Err(err(
            "shape",
            "a tree is round or cone",
            "tree shape: round (leafy, the default) or cone (pine)",
            "use \"shape\":\"round\" or \"cone\"",
        ));
    }
    let pine = shape == AssetShape::Cone;
    let k = p.crowns.unwrap_or(4);
    if !(1..=8).contains(&k) {
        return Err(err(
            "crowns",
            format!("must be 1..=8, got {k}"),
            "int, 1 <= crowns <= 8 (round: leaf clusters; cone: stacked cones)",
            "4 (the default) reads well at game distance",
        ));
    }
    let mut rng = Rng::new(seed_of(p), 0x7472_6565);
    let (vm, fm) = (b.mark(), b.face_mark());
    // Built in a unit-ish box, then scaled to the size.
    b.part(&["trunk"], BARK);
    let top = if pine { 0.85 } else { 0.62 };
    let lean = [rng.range(-0.02, 0.02), rng.range(-0.02, 0.02)];
    let tm = b.mark();
    b.lathe(&[[0.07, 0.0], [0.045, top]], 8, false, 0.0, 0.0, 1.0, 1.0);
    // A slight lean: shear the trunk's top (a rotation would lift its
    // foot off the ground). Shearing keeps the winding.
    b.map_from(tm, |q| [q[0] + lean[0] * q[1], q[1], q[2] + lean[1] * q[1]]);
    let tip = [lean[0] * top, top, lean[1] * top];
    if pine {
        b.part(&["leaves"], LEAVES);
        // Layers from 0.22 up to the apex at 1.0, each overlapping the
        // next, narrower going up.
        let span = 1.0 - 0.22;
        for j in 0..k {
            let f = j as f32 / k as f32;
            let y0 = 0.22 + span * f * 0.85;
            let y1 = if j + 1 == k {
                1.0
            } else {
                y0 + span * rng.range(0.38, 0.48)
            };
            let r = 0.42 * (1.0 - 0.6 * f) * rng.range(0.9, 1.0);
            let turn = rng.range(0.0, TAU);
            let m = b.mark();
            cone(b, &mut rng, r, y0, y1, 8, turn);
            let (dx, dz) = (lean[0] * y0, lean[1] * y0);
            b.map_from(m, |q| [q[0] + dx, q[1], q[2] + dz]);
        }
    } else {
        // Side crowns around the main one, each on a branch.
        let mut side = Vec::new();
        let turn = rng.range(0.0, TAU);
        for i in 1..k {
            let a = turn + TAU * (i - 1) as f32 / (k - 1) as f32 + rng.range(-0.3, 0.3);
            let d = rng.range(0.2, 0.26);
            let c = [
                tip[0] + d * a.sin(),
                rng.range(0.55, 0.7),
                tip[2] + d * a.cos(),
            ];
            let r = rng.range(0.17, 0.22);
            side.push((c, r));
        }
        if !side.is_empty() {
            b.part(&["branches"], BARK);
            for (i, &(c, _)) in side.iter().enumerate() {
                let y = 0.4 + 0.03 * i as f32;
                let from = [lean[0] * y, y, lean[1] * y];
                // Ends well inside the crown.
                let to = [
                    from[0] + 0.8 * (c[0] - from[0]),
                    from[1] + 0.8 * (c[1] - from[1]),
                    from[2] + 0.8 * (c[2] - from[2]),
                ];
                b.beam(from, to, [0.0, 1.0, 0.0], 0.018, 0.018);
            }
        }
        b.part(&["leaves"], LEAVES);
        let main_r = [
            rng.range(0.3, 0.34),
            rng.range(0.24, 0.28),
            rng.range(0.3, 0.34),
        ];
        blob(
            b,
            &mut rng,
            [tip[0], top + 0.12, tip[2]],
            main_r,
            1,
            0.12,
            None,
        );
        for (c, r) in side {
            blob(b, &mut rng, c, [r, 0.85 * r, r], 1, 0.12, None);
        }
    }
    b.fill_box_since(vm, fm, size);
    Ok(())
}

/// Rock: `pieces` lumpy stones (a big one and smaller ones beside it),
/// flattened where they meet the ground, scaled to fill the size. Tags:
/// `rocks`.
pub(crate) fn rock(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let size = size_of(AssetKind::Rock, p);
    let n = p.pieces.unwrap_or(1);
    if !(1..=6).contains(&n) {
        return Err(err(
            "pieces",
            format!("must be 1..=6, got {n}"),
            "int, 1 <= pieces <= 6",
            "1 for a boulder, 3-5 for a rock pile",
        ));
    }
    let mut rng = Rng::new(seed_of(p), 0x726f_636b);
    let (vm, fm) = (b.mark(), b.face_mark());
    b.part(&["rocks"], STONE);
    blob(
        b,
        &mut rng,
        [0.0, 0.0, 0.0],
        [0.5, 0.5, 0.5],
        1,
        0.18,
        Some(-0.3),
    );
    let turn = rng.range(0.0, TAU);
    for i in 1..n {
        let a = turn + TAU * (i - 1) as f32 / (n - 1) as f32 + rng.range(-0.4, 0.4);
        let r = rng.range(0.18, 0.3);
        let d = 0.45 + 0.6 * r;
        // Smaller stones sit lower: their flat bottoms are on the ground
        // too (where they overlap the big one, under it).
        let c = [d * a.sin(), -0.3 + 0.55 * r, d * a.cos()];
        blob(b, &mut rng, c, [r, r, r], 1, 0.2, Some(-0.3));
    }
    b.fill_box_since(vm, fm, size);
    Ok(())
}
