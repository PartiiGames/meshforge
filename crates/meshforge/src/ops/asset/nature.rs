//! Seeded low-poly tree and rock. The `seed` picks the variation; the same
//! seed always builds the same mesh (a small integer hash, plain `f32`).

use super::build::{cross, dot, norm, sincos, sub};
use super::buildings::STONE;
use super::{err, size_of, AssetKind, AssetMaterial, AssetParams, AssetShape, Builder};
use crate::ops::ShapeError;
use std::f32::consts::{PI, TAU};

pub(crate) const BARK: AssetMaterial = AssetMaterial {
    name: "bark",
    color: [0.3, 0.18, 0.1, 1.0],
    metallic: 0.0,
    roughness: 0.9,
    emissive: None,
};
/// Material of a tree's crown.
pub(crate) const LEAVES: AssetMaterial = AssetMaterial {
    name: "leaves",
    color: [0.16, 0.42, 0.12, 1.0],
    metallic: 0.0,
    roughness: 0.8,
    emissive: None,
};

type P3 = [f32; 3];

/// Pictures of the `leaves` atlas (`crate::texture::foliage`), as
/// `[u0, v0, u1, v1]`: a leaf cluster, a pine spray (stem from the bottom
/// up), opaque leaves, a palm frond (stem from left to right).
const LEAF: [f32; 4] = [0.004, 0.004, 0.496, 0.496];
/// [`LEAF`] with a wider margin to the opaque picture next to it, for the
/// round tree's larger cards.
const LEAF_INNER: [f32; 4] = [0.02, 0.02, 0.48, 0.48];
const PINE: [f32; 4] = [0.504, 0.004, 0.996, 0.496];
const SOLID: [f32; 4] = [0.01, 0.51, 0.49, 0.99];
const PALM: [f32; 4] = [0.504, 0.504, 0.996, 0.996];

/// SplitMix64: a tiny deterministic generator.
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u32, salt: u64) -> Self {
        Rng(u64::from(seed) ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }
    /// Uniform in `[0, 1)`.
    #[inline(never)]
    pub(crate) fn unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 40) as f32 / (1u64 << 24) as f32
    }
    /// Uniform in `[a, b)`.
    #[inline(never)]
    pub(crate) fn range(&mut self, a: f32, b: f32) -> f32 {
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
pub(crate) fn blob(
    b: &mut Builder,
    rng: &mut Rng,
    c: P3,
    r: P3,
    detail: u32,
    jitter: f32,
    floor: Option<f32>,
) {
    let (v, mut f) = icosphere(detail);
    let mut pts: Vec<P3> = v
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
    if b.far {
        // Two pyramids on a ring of five.
        let at = |x: f32, y: f32, z: f32| [c[0] + r[0] * x, c[1] + r[1] * y, c[2] + r[2] * z];
        pts = vec![at(0.0, 1.0, 0.0), at(0.0, -1.0, 0.0)];
        f.clear();
        for i in 0..5 {
            let (s, co) = sincos(TAU * i as f32 / 5.0);
            pts.push(at(1.08 * s, 0.0, 1.08 * co));
            let (p, q) = (2 + i, 2 + (i + 1) % 5);
            f.extend([[p, q, 0], [q, p, 1]]);
        }
    }
    let faces: Vec<&[u32]> = f.iter().map(|t| t.as_slice()).collect();
    b.solid(&pts, &faces);
}

/// A closed cone: an `n`-gon base at `y0` (radius `r`, each corner
/// jittered, turned by `turn`) and an apex at `y1`.
fn cone(b: &mut Builder, rng: &mut Rng, r: f32, y0: f32, y1: f32, n: u32, turn: f32) {
    let mut pts: Vec<P3> = (0..n)
        .map(|i| {
            let (s, c) = sincos(turn + TAU * i as f32 / n as f32);
            let k = r * rng.range(0.85, 1.0);
            [k * s, y0, k * c]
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

pub(super) fn seed_of(p: &AssetParams) -> u32 {
    p.seed.unwrap_or(0)
}

/// Dresses the faces since `f0` (triangles) as opaque foliage: each shows
/// its own bit of the atlas's leaf ground, and is lit as part of a crown
/// around `heart`.
fn leafy(b: &mut Builder, rng: &mut Rng, f0: usize, heart: P3) {
    let spots: Vec<[f32; 2]> = (f0..b.face_mark())
        .map(|_| [rng.unit(), rng.unit()])
        .collect();
    let (w, h) = (SOLID[2] - SOLID[0], SOLID[3] - SOLID[1]);
    let side = 0.45;
    b.paint_since(f0, &|f, k| {
        // The corners on a circle inside the picture.
        let (s, c) = sincos(TAU * k as f32 / 3.0);
        let o = spots[f];
        [
            SOLID[0] + w * (0.5 * side + o[0] * (1.0 - side) + 0.5 * side * s),
            SOLID[1] + h * (0.5 * side + o[1] * (1.0 - side) + 0.5 * side * c),
        ]
    });
    b.lit_from(f0, heart);
}

/// The trunk: level rings along `path`, flared into root lobes at the
/// ground.
fn trunk(b: &mut Builder, path: &[P3], r: &[f32], flare: f32, turn: f32) {
    let n = if b.far { 6 } else { 10 };
    let secs: Vec<Vec<P3>> = path
        .iter()
        .zip(r)
        .map(|(p, &r)| {
            let low = (1.0 - p[1] / 0.12).max(0.0);
            (0..n)
                .map(|j| {
                    let a = TAU * j as f32 / n as f32;
                    let (s, c) = sincos(a);
                    let (l, _) = sincos(5.0 * a + turn);
                    let k = r * (1.0 + flare * low * low * (0.75 + 0.45 * l));
                    [p[0] + k * s, p[1], p[2] + k * c]
                })
                .collect()
        })
        .collect();
    b.loft(&secs);
}

/// Tree: a bent, tapered trunk flared at the root, and foliage, scaled to
/// fill the size. `round` (default): a crown on top and `crowns - 1`
/// smaller ones around it, each held by a branch that ends inside it.
/// `cone`: a pine of `crowns` tiers. `palm`: a leaning ringed trunk under
/// `3 + 2 crowns` arched fronds, with coconuts. Plain crowns are faceted
/// clumps; textured ones a dark clump inside a shell of leaf cards (closed
/// lenses cut out by the texture's alpha). Tags: `trunk`, `branches`
/// (round), `leaves`, `coconuts` (palm).
pub(crate) fn tree(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let shape = p.shape.unwrap_or(AssetShape::Round);
    let size = size_of(AssetKind::Tree, p);
    if !matches!(
        shape,
        AssetShape::Round | AssetShape::Cone | AssetShape::Palm
    ) {
        return Err(err(
            "shape",
            "a tree is round, cone or palm",
            "tree shape: round (leafy, the default), cone (pine) or palm",
            "use \"shape\":\"round\", \"cone\" or \"palm\"",
        ));
    }
    if p.far && shape != AssetShape::Palm {
        return Err(err(
            "far",
            "of the trees only the palm has a far version",
            "far with \"shape\":\"palm\"",
            "drop \"far\" and use decimate: leaf cards simplify well",
        ));
    }
    let k = p.crowns.unwrap_or(4);
    if !(1..=8).contains(&k) {
        return Err(err(
            "crowns",
            format!("must be 1..=8, got {k}"),
            "int, 1 <= crowns <= 8 (round: leaf clusters; cone: tiers; palm: 3 + 2 crowns fronds)",
            "4 (the default) reads well at game distance",
        ));
    }
    let mut rng = Rng::new(seed_of(p), 0x7472_6565);
    let (vm, fm) = (b.mark(), b.face_mark());
    // Built in a unit-ish box, then scaled to the size.
    b.part(&["trunk"], BARK);
    let leaves_from = match shape {
        AssetShape::Cone => pine(b, &mut rng, k),
        AssetShape::Palm => palm(b, &mut rng, k),
        _ => {
            // A crown as wide as the box allows: a narrow one is stacked,
            // a wide one is one broad mass.
            let wide = 0.25 * (size[0] + size[2]) / size[1];
            if wide < 0.32 {
                round(b, &mut rng, k)
            } else {
                broad(b, &mut rng, k, wide.min(0.55))
            }
        }
    };
    let s = b.fill_box_since(vm, fm, size);
    // Bark: `u` along the wood, `v` around it.
    b.scale_uvs(fm..leaves_from, [s[1], 0.5 * (s[0] + s[2])]);
    if !b.cards {
        b.box_uvs(leaves_from..b.face_mark());
    }
    Ok(())
}

/// A square leaf card: its middle, normal, the axes across it, half its side.
struct Card {
    at: P3,
    n: P3,
    a: P3,
    b: P3,
    h: f32,
}

impl Card {
    fn new(at: P3, n: P3, up: P3, h: f32) -> Card {
        let a = norm(cross(up, n));
        let b = cross(n, a);
        Card { at, n, a, b, h }
    }

    /// The point at `x`, `y` (-1..=1).
    fn point(&self, x: f32, y: f32) -> P3 {
        [0, 1, 2].map(|k| self.at[k] + self.h * (x * self.a[k] + y * self.b[k]))
    }

    /// A side of `o` passes through the card.
    fn cut_by(&self, o: &Card) -> bool {
        let c = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
            .map(|(x, y)| sub(o.point(x, y), self.at));
        (0..4).any(|i| {
            let (p, q) = (c[i], c[(i + 1) % 4]);
            let (dp, dq) = (dot(p, self.n), dot(q, self.n));
            if dp * dq >= 0.0 {
                return false;
            }
            let t = dp / (dp - dq);
            let x = [0, 1, 2].map(|k| p[k] + t * (q[k] - p[k]));
            dot(x, self.a).abs() <= self.h && dot(x, self.b).abs() <= self.h
        })
    }

    /// Part of the card is inside a core: triangles, star-shaped about a
    /// middle.
    fn in_core(&self, (c, tris): &(P3, Vec<[P3; 3]>)) -> bool {
        let steps = [-1.0, -0.5, 0.0, 0.5, 1.0];
        steps.iter().any(|&x| {
            steps.iter().any(|&y| {
                let q = sub(self.point(x, y), *c);
                tris.iter().any(|t| {
                    let [u, v, w] = t.map(|p| sub(p, *c));
                    dot(q, cross(u, v)) >= 0.0
                        && dot(q, cross(v, w)) >= 0.0
                        && dot(q, cross(w, u)) >= 0.0
                        && dot(sub(q, u), cross(sub(v, u), sub(w, u))) <= 0.0
                })
            })
        })
    }
}

/// Every card ends up held by a core, itself or through other cards: one
/// that is not moves in towards its clump's middle until it is. `part` gives
/// a card and that middle.
fn hold_cards<T>(
    all: &mut [T],
    part: impl Fn(&mut T) -> (&mut Card, P3),
    cores: &[(P3, Vec<[P3; 3]>)],
) {
    let mut cards: Vec<(&mut Card, P3)> = all.iter_mut().map(part).collect();
    let in_core = |c: &Card| cores.iter().any(|x| c.in_core(x));
    let meet = |a: &Card, b: &Card| a.cut_by(b) || b.cut_by(a);
    let mut held: Vec<bool> = cards.iter().map(|c| in_core(c.0)).collect();
    let mut from: Vec<usize> = (0..held.len()).filter(|&i| held[i]).collect();
    loop {
        // What the held cards hold.
        while let Some(i) = from.pop() {
            for j in 0..cards.len() {
                if !held[j] && meet(cards[i].0, cards[j].0) {
                    held[j] = true;
                    from.push(j);
                }
            }
        }
        let Some(i) = held.iter().position(|h| !h) else {
            return;
        };
        // At the middle it is inside the core, so this ends.
        for _ in 0..40 {
            let c = cards[i].1;
            let card = &mut *cards[i].0;
            card.at = [0, 1, 2].map(|k| c[k] + 0.9 * (card.at[k] - c[k]));
            if in_core(cards[i].0)
                || (0..cards.len()).any(|j| held[j] && meet(cards[i].0, cards[j].0))
            {
                break;
            }
        }
        held[i] = true;
        from.push(i);
    }
}

/// A crown clump: a faceted blob, or with cut-out leaves a dark core in a
/// shell of `cards` leaf cards, lit as a ball around `heart`.
fn clump(b: &mut Builder, rng: &mut Rng, c: P3, r: P3, cards: u32, heart: P3) {
    if !b.cards {
        blob(b, rng, c, r, 1, 0.12, None);
        return;
    }
    let (m, f0) = (b.mark(), b.face_mark());
    blob(b, rng, c, r.map(|x| 0.8 * x), 1, 0.1, None);
    // One picture wrapped over the core from its top (its one seamless
    // skin lets it simplify for a far version).
    let (w, h) = (SOLID[2] - SOLID[0], SOLID[3] - SOLID[1]);
    b.uv_by_position(f0, &|q| {
        let d = norm([0, 1, 2].map(|k| (q[k] - c[k]) / r[k]));
        let flat = (d[0] * d[0] + d[2] * d[2]).sqrt().max(1e-6);
        let k = 0.46 * (0.5 - 0.5 * d[1]).max(0.0).sqrt() / flat;
        [
            SOLID[0] + w * (0.5 + k * d[0]),
            SOLID[1] + h * (0.5 + k * d[2]),
        ]
    });
    b.lit_from(f0, heart);
    b.shade_since(m, &|_| 0.6);
    let turn = rng.range(0.0, TAU);
    for i in 0..cards {
        // A sunflower spiral covers the clump evenly.
        let y = 1.0 - 2.0 * (i as f32 + 0.5) / cards as f32;
        let (s, co) = sincos(turn + 2.399_963 * i as f32);
        let q = (1.0 - y * y).sqrt();
        let d = [q * s, y, q * co];
        // Turned about the vertical, alternately left and right: a card on
        // the clump's outline shows its face, never its thin edge.
        let flat = (d[0] * d[0] + d[2] * d[2]).sqrt().max(1e-6);
        let side = [d[2] / flat, 0.0, -d[0] / flat];
        let (st, ct) = sincos(rng.range(0.5, 0.8) * if i % 2 == 0 { 1.0 } else { -1.0 });
        let n = norm([0, 1, 2].map(|k| ct * d[k] + st * side[k]));
        let deep = 0.84 - 0.16 * y.abs();
        let at = [0, 1, 2].map(|k| c[k] + d[k] * r[k] * deep * rng.range(0.9, 1.12));
        // Leaves point up and outward.
        let lean = rng.range(-0.7, 0.7);
        let up = norm([
            0.5 * d[0] + lean * side[0],
            1.0,
            0.5 * d[2] + lean * side[2],
        ]);
        let up = if (up[0] * n[0] + up[1] * n[1] + up[2] * n[2]).abs() > 0.95 {
            side
        } else {
            up
        };
        let h = 0.76 * r[0] * rng.range(0.88, 1.12);
        let f0 = b.face_mark();
        b.card(at, n, up, [h, h], LEAF, heart);
        b.tone_since(f0, rng.range(0.82, 1.0));
    }
    // Lit tops, dark undersides: depth without any light.
    b.shade_since(m, &|q| 0.8 + 0.3 * (q[1] - c[1]) / r[1]);
}

fn round(b: &mut Builder, rng: &mut Rng, k: u32) -> usize {
    let top = 0.7;
    let lean = [rng.range(-0.03, 0.03), rng.range(-0.03, 0.03)];
    let bend = [rng.range(-0.015, 0.015), rng.range(-0.015, 0.015)];
    let on = |y: f32| {
        let t = y / top;
        let w = t * (1.0 - t) * 4.0;
        [lean[0] * t + bend[0] * w, y, lean[1] * t + bend[1] * w]
    };
    let ys = [0.0, 0.03, 0.07, 0.12, 0.22, 0.4, top];
    let r = [0.06, 0.056, 0.051, 0.047, 0.042, 0.032, 0.014];
    trunk(b, &ys.map(on), &r, 1.0, rng.range(0.0, TAU));
    let tip = on(top);
    // Side clumps around the top one, each on a branch, at different
    // heights: grown into each other, but each a clear clump.
    let step = |i: u32| {
        let x = 0.618_034 * i as f32;
        x - x.floor()
    };
    let mut side = Vec::new();
    let turn = rng.range(0.0, TAU);
    for i in 1..k {
        let a = turn + TAU * (i - 1) as f32 / (k - 1) as f32 + rng.range(-0.25, 0.25);
        let d = rng.range(0.135, 0.155);
        let (s, c) = sincos(a);
        let y = 0.47 + 0.19 * step(i) + rng.range(-0.01, 0.01);
        let c = [tip[0] + d * s, y, tip[2] + d * c];
        let r = (0.166 - 0.006 * k as f32) * rng.range(0.92, 1.08);
        side.push((c, [r, 0.88 * r, r]));
    }
    if !side.is_empty() {
        b.part(&["branches"], BARK);
        for (i, &(c, _)) in side.iter().enumerate() {
            let y = 0.16 + 0.07 * i as f32 / side.len() as f32;
            let from = on(y);
            // Out, then up into the crown, ending at its heart.
            let mid = [
                from[0] + 0.6 * (c[0] - from[0]),
                from[1] + 0.4 * (c[1] - from[1]),
                from[2] + 0.6 * (c[2] - from[2]),
            ];
            b.tube(
                &[from, mid, c],
                &[0.026, 0.019, 0.008],
                6,
                norm([c[2] - from[2], 0.0, from[0] - c[0]]),
            );
        }
    }
    let leaves_from = b.face_mark();
    b.part(&["leaves"], LEAVES);
    let m = b.mark();
    // The top clump, broader where the others are few.
    let r = 0.153 + 0.06 / k as f32;
    let main = if k == 1 {
        ([tip[0], 0.64, tip[2]], [0.23, 0.3, 0.23], 40)
    } else {
        let h = 1.12 * r;
        ([tip[0], 0.98 - h, tip[2]], [r, h, r], 16)
    };
    // Lit mostly as balls of their own, a little as one crown.
    let heart = |c: P3| {
        let mid = [tip[0], 0.5, tip[2]];
        [0, 1, 2].map(|k| 0.6 * c[k] + 0.4 * mid[k])
    };
    // About the same number of cards in all, whatever the number of clumps.
    // A card keeps four triangles in a far version of 300: no more of them.
    let each = 36 / (k - 1).max(1);
    let side = side.into_iter().map(|(c, r)| (c, r, each));
    for (c, r, cards) in std::iter::once(main).chain(side) {
        clump(b, rng, c, r, cards, heart(c));
    }
    if b.cards {
        b.shade_since(m, &|q| 0.86 + 0.18 * (q[1] - 0.3) / 0.65);
    }
    leaves_from
}

/// A broad round tree in a box of height 1 and half width `w`: a wide dome
/// with `k - 1` lumps grown into its rim, their branches lost inside it.
fn broad(b: &mut Builder, rng: &mut Rng, k: u32, w: f32) -> usize {
    let top = 0.72;
    let lean = [rng.range(-0.03, 0.03), rng.range(-0.03, 0.03)];
    let bend = [rng.range(-0.02, 0.02), rng.range(-0.02, 0.02)];
    let on = |y: f32| {
        let t = y / top;
        let q = t * (1.0 - t) * 4.0;
        [lean[0] * t + bend[0] * q, y, lean[1] * t + bend[1] * q]
    };
    let ys = [0.0, 0.03, 0.07, 0.12, 0.22, 0.4, top];
    let r = [0.066, 0.061, 0.056, 0.052, 0.047, 0.038, 0.014];
    trunk(b, &ys.map(on), &r, 1.0, rng.range(0.0, TAU));
    let tip = on(top);
    // The dome, lower and wider the more lumps carry the outline.
    let mut clumps = vec![if k == 1 {
        ([tip[0], 0.7, tip[2]], [0.92 * w, 0.29, 0.92 * w])
    } else {
        let q = w * (0.6 + 0.3 / k as f32);
        ([tip[0], 0.735, tip[2]], [q, 0.25, q])
    }];
    let turn = rng.range(0.0, TAU);
    for i in 1..k {
        let a = turn + TAU * (i - 1) as f32 / (k - 1) as f32 + rng.range(-0.3, 0.3);
        let (s, c) = sincos(a);
        let q = w * (0.54 - 0.02 * k as f32) * rng.range(0.9, 1.12);
        let d = w * 0.96 - q;
        let x = 0.618_034 * i as f32;
        let y = 0.56 + 0.12 * (x - x.floor()) + rng.range(-0.01, 0.01);
        clumps.push(([tip[0] + d * s, y, tip[2] + d * c], [q, 0.17, q]));
    }
    if k > 1 {
        b.part(&["branches"], BARK);
        for (i, &(c, _)) in clumps[1..].iter().enumerate() {
            let from = on(0.25 + 0.07 * i as f32 / (k - 1) as f32);
            let mid = [
                from[0] + 0.5 * (c[0] - from[0]),
                from[1] + 0.55 * (c[1] - from[1]),
                from[2] + 0.5 * (c[2] - from[2]),
            ];
            b.tube(
                &[from, mid, c],
                &[0.028, 0.02, 0.008],
                6,
                norm([c[2] - from[2], 0.0, from[0] - c[0]]),
            );
        }
    }
    let leaves_from = b.face_mark();
    b.part(&["leaves"], LEAVES);
    if !b.cards {
        for (c, r) in clumps {
            blob(b, rng, c, r, 1, 0.12, None);
        }
        return leaves_from;
    }
    let m = b.mark();
    let mid = [tip[0], 0.52, tip[2]];
    let hearts: Vec<P3> = clumps
        .iter()
        .map(|(c, _)| [0, 1, 2].map(|k| 0.45 * c[k] + 0.55 * mid[k]))
        .collect();
    let (uw, uh) = (SOLID[2] - SOLID[0], SOLID[3] - SOLID[1]);
    let mut cores = Vec::with_capacity(clumps.len());
    for (&(c, r), &heart) in clumps.iter().zip(&hearts) {
        // The dark inside, well behind the cards: gaps show at the edge.
        let (m, f0) = (b.mark(), b.face_mark());
        blob(b, rng, c, r.map(|x| 0.7 * x), 1, 0.12, None);
        // One picture wrapped from the side that shows (outward and up)
        // around to the hidden one: no seam to stop a far version, and
        // little stretch on the outside.
        let pole = norm([c[0] - tip[0], 0.5 * w, c[2] - tip[2]]);
        let ea = norm(if pole[1] > 0.99 {
            [1.0, 0.0, 0.0]
        } else {
            [pole[2], 0.0, -pole[0]]
        });
        let eb = cross(pole, ea);
        b.uv_by_position(f0, &|q| {
            let d = norm([0, 1, 2].map(|k| (q[k] - c[k]) / r[k]));
            let on = |e: P3| d[0] * e[0] + d[1] * e[1] + d[2] * e[2];
            let (x, y) = (on(ea), on(eb));
            let across = (x * x + y * y).sqrt().max(1e-6);
            let k = 0.47 / PI * libm::atan2f(across, on(pole)) / across;
            [SOLID[0] + uw * (0.5 + k * x), SOLID[1] + uh * (0.5 + k * y)]
        });
        b.lit_from(f0, heart);
        b.shade_since(m, &|_| 0.74);
        cores.push((c, b.triangles_since(f0)));
    }
    // Cards go where the crown shows: evenly over the spots of a spiral
    // around each clump that are not inside its neighbours.
    let count = |i: usize| match (i, k) {
        (0, 1) => 48,
        (0, _) => 19,
        _ => 34 / (k - 1),
    };
    let mut cards = Vec::new();
    for (i, (&(c, r), &heart)) in clumps.iter().zip(&hearts).enumerate() {
        let n = count(i);
        let spots = 4 * n;
        let turn = rng.range(0.0, TAU);
        let all: Vec<P3> = (0..spots)
            .map(|j| {
                let y = 1.0 - 2.0 * (j as f32 + 0.5) / spots as f32;
                let (s, co) = sincos(turn + 2.399_963 * j as f32);
                let q = (1.0 - y * y).sqrt();
                [q * s, y, q * co]
            })
            .collect();
        let shows = |d: &P3| {
            let p = [0, 1, 2].map(|k| c[k] + d[k] * r[k]);
            clumps.iter().enumerate().all(|(o, (c, r))| {
                let e = [0, 1, 2].map(|k| (p[k] - c[k]) / r[k]);
                o == i || e[0] * e[0] + e[1] * e[1] + e[2] * e[2] > 0.85
            })
        };
        let mut at: Vec<P3> = all.iter().copied().filter(shows).collect();
        if at.len() < n as usize {
            at = all;
        }
        // `n` of them, each the farthest from those before it: no bare
        // patch whatever the neighbours cover.
        let mut gap = vec![f32::MAX; at.len()];
        let mut chosen = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let mut j = 0;
            for (q, g) in gap.iter().enumerate() {
                if *g > gap[j] {
                    j = q;
                }
            }
            let d = at[j];
            chosen.push(d);
            for (g, p) in gap.iter_mut().zip(&at) {
                let e = [p[0] - d[0], p[1] - d[1], p[2] - d[2]];
                *g = g.min(e[0] * e[0] + e[1] * e[1] + e[2] * e[2]);
            }
        }
        // A clump is lighter or darker as a whole.
        let tone = rng.range(0.84, 1.0);
        for (j, d) in chosen.into_iter().enumerate() {
            let flat = (d[0] * d[0] + d[2] * d[2]).sqrt().max(1e-6);
            let side = [d[2] / flat, 0.0, -d[0] / flat];
            let along = cross(d, side);
            // A card flat on the crown would show its thin edge all along
            // the outline: they lift off it like shingles, neighbours to
            // opposite sides, and below the top every other one stands out
            // from it. Near the top they lie flatter and close it.
            let flip = if j % 2 == 0 { 1.0 } else { -1.0 };
            let stands = j % 2 == 1 && d[1] < 0.5;
            let tilt = if stands {
                rng.range(1.25, 1.45)
            } else {
                rng.range(0.6, 0.9)
            };
            let (st, ct) = sincos(tilt * (1.0 - 0.8 * d[1].max(0.0) * d[1].max(0.0)));
            let (sp, cp) = sincos(rng.range(-0.3, 0.3));
            let n = norm([0, 1, 2].map(|k| ct * d[k] + flip * st * (cp * side[k] + sp * along[k])));
            let deep = rng.range(0.78, 1.0) * if stands { 0.85 } else { 1.0 };
            let at = [0, 1, 2].map(|k| c[k] + d[k] * r[k] * deep);
            // Leaves point up and outward, each spray its own way.
            let lean = rng.range(-1.0, 1.0);
            let up = norm([
                0.5 * d[0] + lean * side[0],
                1.0,
                0.5 * d[2] + lean * side[2],
            ]);
            let up = if (up[0] * n[0] + up[1] * n[1] + up[2] * n[2]).abs() > 0.95 {
                side
            } else {
                up
            };
            let h = 0.18 * rng.range(0.88, 1.1);
            let tone = tone * rng.range(0.88, 1.0);
            cards.push((Card::new(at, n, up, h), up, c, heart, tone));
        }
    }
    hold_cards(&mut cards, |c| (&mut c.0, c.2), &cores);
    for (card, up, _, heart, tone) in cards {
        let f0 = b.face_mark();
        b.card(card.at, card.n, up, [card.h; 2], LEAF_INNER, heart);
        b.tone_since(f0, tone);
    }
    // Lit tops, darker undersides, over the crown as a whole.
    b.shade_since(m, &|q| 0.74 + 0.34 * ((q[1] - 0.4) / 0.55).clamp(0.0, 1.0));
    leaves_from
}

fn pine(b: &mut Builder, rng: &mut Rng, k: u32) -> usize {
    let lean = [rng.range(-0.02, 0.02), rng.range(-0.02, 0.02)];
    let on = |y: f32| [lean[0] * y, y, lean[1] * y];
    let ys = [0.0, 0.03, 0.08, 0.14, 0.45, 0.85];
    trunk(
        b,
        &ys.map(on),
        &[0.03, 0.029, 0.027, 0.025, 0.02, 0.008],
        0.8,
        rng.range(0.0, TAU),
    );
    let leaves_from = b.face_mark();
    b.part(&["leaves"], LEAVES);
    // Tiers from 0.18 up to the apex at 1.0, each overlapping the next,
    // narrower going up.
    let span = 1.0 - 0.18;
    let heart = on(0.1);
    for j in 0..k {
        let f = j as f32 / k as f32;
        let y0 = 0.18 + span * f * 0.9;
        let y1 = if j + 1 == k {
            1.0
        } else {
            (y0 + span * rng.range(1.5, 1.8) / (k as f32 + 0.6)).min(0.97)
        };
        let r = 0.24 * (1.0 - 0.72 * f) * rng.range(0.92, 1.0);
        let turn = rng.range(0.0, TAU);
        let (m, f0) = (b.mark(), b.face_mark());
        let core = if b.cards { 0.5 } else { 1.0 };
        cone(b, rng, core * r, y0 + (1.0 - core) * 0.1, y1, 9, turn);
        let o = on(y0);
        b.map_from(m, &|q| [q[0] + o[0], q[1], q[2] + o[2]]);
        if !b.cards {
            continue;
        }
        leafy(b, rng, f0, heart);
        b.shade_since(m, &|_| 0.42);
        // Skirts of drooping sprays in three rows: each a ruffled cone,
        // one spray to a side, its cut-out tips the ragged rim.
        for row in 0..3 {
            let g = row as f32 / 3.0;
            let (rr, yb) = (r * (1.0 - 0.5 * g), y0 + g * (y1 - y0) * 0.7);
            let n = if j + 1 == k { 7 } else { 9 };
            let apex = [o[0], yb + 0.62 * rr + 0.02, o[2]];
            let mut pts: Vec<P3> = (0..n)
                .map(|i| {
                    let (s, c) = sincos(turn + TAU * (i as f32 + 1.5 * g) / n as f32);
                    let k = rr * rng.range(0.98, 1.2);
                    [o[0] + k * s, yb - rr * rng.range(0.05, 0.3), o[2] + k * c]
                })
                .collect();
            pts.push(apex);
            pts.push([apex[0], apex[1] - 0.16 * rr, apex[2]]);
            let mut faces: Vec<[u32; 3]> = Vec::new();
            for i in 0..n {
                let i1 = (i + 1) % n;
                faces.push([n, i, i1]);
                faces.push([n + 1, i1, i]);
            }
            let refs: Vec<&[u32]> = faces.iter().map(|f| f.as_slice()).collect();
            let (m, f0) = (b.mark(), b.face_mark());
            b.solid(&pts, &refs);
            // The stem at the trunk, the spray's sides on the cone's edges.
            b.uv_by_vertex(f0, &|f, v| {
                let side = (v + n as usize - (f / 2) - m) % n as usize;
                if v >= m + n as usize {
                    [0.5 * (PINE[0] + PINE[2]), PINE[3] - 0.03]
                } else if side == 0 {
                    [PINE[0], PINE[1]]
                } else {
                    [PINE[2], PINE[1]]
                }
            });
            b.lit_from(f0, heart);
            b.tone_since(f0, rng.range(0.85, 1.0));
            // Bright tips, dark at the trunk.
            b.shade_since(m, &|q| {
                let d = ((q[0] - o[0]) * (q[0] - o[0]) + (q[2] - o[2]) * (q[2] - o[2])).sqrt();
                0.5 + 0.5 * d / rr
            });
        }
    }
    leaves_from
}

fn palm(b: &mut Builder, rng: &mut Rng, k: u32) -> usize {
    let (s, c) = sincos(rng.range(0.0, TAU));
    let lean = rng.range(0.09, 0.14);
    let top = 0.77;
    // Leaning out, then straightening up.
    let on = |y: f32| {
        let t = y / top;
        let d = lean * t * (2.0 - t);
        [d * s, y, d * c]
    };
    // Rings: a step in the radius at each old leaf scar.
    let rings = 9;
    let (mut path, mut rad) = (vec![on(0.0), on(0.035)], vec![0.036, 0.03]);
    for i in 1..=rings {
        let y = 0.035 + (top - 0.035) * i as f32 / rings as f32;
        let r = 0.027 - 0.009 * i as f32 / rings as f32;
        path.push(on(y - 0.008));
        rad.push(1.14 * r);
        if i < rings {
            path.push(on(y));
            rad.push(0.94 * r);
        }
    }
    if b.far {
        path = [0.0, 0.035, 0.4, top].map(on).to_vec();
        rad = vec![0.036, 0.03, 0.0235, 0.019];
    }
    trunk(b, &path, &rad, 0.6, 0.0);
    let bark_to = b.face_mark();
    let tip = on(top);
    let n = 3 + 2 * k;
    let turn = rng.range(0.0, TAU);
    b.part(&["leaves"], LEAVES);
    for i in 0..n {
        // In turn: one stands high, one hangs low, one reaches out.
        let (reach, rise, fall) =
            [(0.32, 0.17, 0.0), (0.31, 0.05, 0.24), (0.36, 0.11, 0.1)][(i % 3) as usize];
        let (s, c) = sincos(turn + TAU * (i as f32 + rng.range(-0.2, 0.2)) / n as f32);
        let len = reach * rng.range(0.94, 1.06);
        let rise = rise * rng.range(0.9, 1.1);
        let (cards, wide, far) = (b.cards, 0.088, b.far);
        let along: Vec<f32> = match (far, n) {
            (false, _) => (0..=6).map(|j| j as f32 / 6.0).collect(),
            (true, 0..=11) => vec![0.0, 0.35, 0.75, 1.0],
            (true, _) => vec![0.0, 0.45, 1.0],
        };
        let secs: Vec<Vec<P3>> = along
            .iter()
            .map(|&t| {
                let d = 0.006 + len * t;
                let y = tip[1] - 0.008 + rise * 2.4 * t - (rise * 1.4 + fall) * t * t;
                let w = if cards {
                    // Narrow where the fronds meet.
                    wide * (0.12 + 2.2 * t).min(1.0)
                } else {
                    wide * (0.12 + 3.2 * t * (1.0 - t)).min(0.75) * (1.0 - 0.6 * t)
                };
                // The tip comes to a point.
                let t3 = t * t * t;
                let w = if far && cards {
                    // The picture has the point.
                    w * (1.0 - 0.5 * t3)
                } else {
                    w * (1.0 - 0.85 * t3 * t3)
                };
                let o = [tip[0] + d * s, y, tip[2] + d * c];
                // Folded down along the rib, flat at both ends.
                let fold = 1.3 * t * (1.0 - t) * w;
                let e = 0.03 * w + 0.0015;
                let mut ring = [
                    [o[0] + w * c, o[1] - fold, o[2] - w * s],
                    [o[0], o[1] + e, o[2]],
                    [o[0] - w * c, o[1] - fold, o[2] + w * s],
                    [o[0], o[1] - e, o[2]],
                ]
                .to_vec();
                if far {
                    // Flat below: no underside of the rib.
                    ring.truncate(3);
                }
                ring
            })
            .collect();
        let (v0, f0) = (b.mark(), b.face_mark());
        b.loft(&secs);
        if cards {
            let across = [0.0, 0.5, 1.0, 0.5];
            b.frond_uvs(f0, v0, &along, &across[..if far { 3 } else { 4 }], PALM);
            b.tone_since(f0, rng.range(0.82, 1.0));
            b.lit_from(f0, [tip[0], tip[1] - 0.35, tip[2]]);
        }
        b.shade_since(v0, &|q| {
            let d = ((q[0] - tip[0]) * (q[0] - tip[0]) + (q[2] - tip[2]) * (q[2] - tip[2])).sqrt();
            0.6 + 0.4 * d / len
        });
    }
    b.part(&["coconuts"], BARK);
    let m = b.mark();
    for i in 0..3 {
        let (s, c) = sincos(turn + TAU * i as f32 / 3.0);
        let r = 0.027;
        blob(
            b,
            rng,
            [tip[0] + 0.036 * s, tip[1] - 0.034, tip[2] + 0.036 * c],
            [r, r, r],
            1,
            0.03,
            None,
        );
    }
    b.shade_since(m, &|_| 0.8);
    bark_to
}

/// How many stones a rock has.
pub(super) fn pieces_of(p: &AssetParams) -> Result<u32, ShapeError> {
    let n = p.pieces.unwrap_or(1);
    if !(1..=6).contains(&n) {
        return Err(err(
            "pieces",
            format!("must be 1..=6, got {n}"),
            "int, 1 <= pieces <= 6",
            "1 for a boulder, 3-5 for a rock pile",
        ));
    }
    Ok(n)
}

/// Rock: `pieces` chiselled stones (a big one and smaller ones beside it),
/// flattened where they meet the ground, scaled to fill the size. Tags:
/// `rocks`.
pub(crate) fn rock(b: &mut Builder, p: &AssetParams) -> Result<(), ShapeError> {
    let size = size_of(AssetKind::Rock, p);
    let n = pieces_of(p)?;
    let mut rng = Rng::new(seed_of(p), 0x726f_636b);
    let (vm, fm) = (b.mark(), b.face_mark());
    b.part(&["rocks"], STONE);
    stone(b, &mut rng, [0.0, 0.0, 0.0], 0.5, -0.3);
    let turn = rng.range(0.0, TAU);
    for i in 1..n {
        let a = turn + TAU * (i - 1) as f32 / (n - 1) as f32 + rng.range(-0.4, 0.4);
        let r = rng.range(0.18, 0.3);
        let d = 0.45 + 0.6 * r;
        // Smaller stones sit lower: their flat bottoms are on the ground
        // too (where they overlap the big one, under it).
        let (s, co) = sincos(a);
        stone(b, &mut rng, [d * s, -0.3 + 0.55 * r, d * co], r, -0.3);
    }
    b.fill_box_since(vm, fm, size);
    b.facet_uvs(fm..b.face_mark());
    // Lighter on top, darker in the hollows below.
    b.shade_since(vm, &|q| 0.7 + 0.3 * (q[1] / size[1]));
    Ok(())
}

/// A stone about `c`: a sphere cut by random planes (broad flat faces with
/// clear edges between them), slightly rough; points below `floor` are
/// lifted onto it.
fn stone(b: &mut Builder, rng: &mut Rng, c: P3, r: f32, floor: f32) {
    let (v, f) = icosphere(2);
    let mut cuts: Vec<(P3, f32)> = Vec::new();
    for i in 0..13 {
        let y = 1.0 - 2.0 * (i as f32 + 0.5) / 13.0;
        let (s, co) = sincos(2.399_963 * i as f32 + rng.range(-0.5, 0.5));
        let q = (1.0 - y * y).sqrt();
        let n = norm([q * s, y + rng.range(-0.2, 0.2), q * co]);
        cuts.push((n, rng.range(0.68, 0.92)));
    }
    let pts: Vec<P3> = v
        .iter()
        .map(|d| {
            // Star-shaped about the centre: it never folds.
            let mut k = 1.0f32;
            for (n, w) in &cuts {
                let q = n[0] * d[0] + n[1] * d[1] + n[2] * d[2];
                if q > 1e-3 {
                    k = k.min(w / q);
                }
            }
            let k = r * k * (1.0 + rng.range(-0.018, 0.018));
            [
                c[0] + d[0] * k,
                (c[1] + d[1] * k).max(floor),
                c[2] + d[2] * k,
            ]
        })
        .collect();
    let faces: Vec<&[u32]> = f.iter().map(|t| t.as_slice()).collect();
    b.solid(&pts, &faces);
}
