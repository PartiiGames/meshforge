//! Synthetic test grooms: a sphere head with a scalp cap (wanted coverage
//! from a hairline), shoulders, and guide strands for a few styles, grown
//! procedurally with clumps. Deterministic; no external data.

use super::geom::{dist, lerp3, smoothstep, Surface};
use super::physics::{Collider, Colliders};
use super::{Guides, Scalp, Strand, StrandRoot, TriSurface};
use crate::math::{add, cross, dot, length, normalize, scale, sub, Point3, Vec3};
use crate::mesh::Mesh;

/// A synthetic style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// Short, combed back (rigid).
    Short,
    /// Chin-length bob.
    Bob,
    /// Shoulder length with a centre parting.
    CentrePart,
    /// Long, below the shoulders.
    Long,
}

impl Style {
    /// Every style.
    pub const ALL: [Style; 4] = [Style::Short, Style::Bob, Style::CentrePart, Style::Long];

    /// Name.
    pub fn name(self) -> &'static str {
        match self {
            Style::Short => "short",
            Style::Bob => "bob",
            Style::CentrePart => "centre-part",
            Style::Long => "long",
        }
    }

    /// Parses a name.
    pub fn parse(s: &str) -> Option<Style> {
        Style::ALL.into_iter().find(|x| x.name() == s || x.name().replace('-', "_") == s)
    }
}

/// A synthetic groom with its head.
#[derive(Clone, Debug, PartialEq)]
pub struct SynthGroom {
    /// Style.
    pub style: Style,
    /// Guide strands.
    pub guides: Guides,
    /// Scalp (the whole head skin, with wanted coverage).
    pub scalp: Scalp,
    /// Head mesh (same surface as the scalp).
    pub head: TriSurface,
    /// Shoulders (a clothed capsule), for renders and physics.
    pub shoulders: TriSurface,
    /// Colliders.
    pub colliders: Colliders,
    /// Head centre.
    pub center: Point3,
    /// Head radius.
    pub radius: f32,
}

/// Size of a synthetic groom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SynthOptions {
    /// Strands.
    pub strands: u32,
    /// Strands per clump (on average).
    pub per_clump: u32,
    /// Head mesh segments (rings = half).
    pub head_segments: u32,
}

impl Default for SynthOptions {
    fn default() -> Self {
        SynthOptions {
            strands: 3000,
            per_clump: 6,
            head_segments: 64,
        }
    }
}

fn hash(i: u64) -> f32 {
    let mut z = i.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 24) as f32
}

fn tri_surface(m: &Mesh) -> TriSurface {
    let t = m.to_tri_mesh();
    TriSurface {
        positions: t.positions,
        triangles: t.indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
    }
}

/// Hairline height (in head radii, relative to the centre) at azimuth `az`
/// (0 = front).
fn hairline(az: f32) -> f32 {
    let a = az.abs();
    0.42 + (-0.55 - 0.42) * smoothstep(0.5, 2.9, a)
}

fn coverage_of(n: Vec3) -> f32 {
    let az = n[0].atan2(n[2]);
    let h = hairline(az);
    // Ears: a bare patch at the sides.
    let ear = smoothstep(0.88, 0.95, n[0].abs()) * smoothstep(0.3, 0.2, (n[1] + 0.05).abs());
    (smoothstep(h - 0.05, h + 0.05, n[1]) * (1.0 - ear)).clamp(0.0, 1.0)
}

/// Fibonacci points on the unit sphere.
fn fib(n: u32) -> Vec<Vec3> {
    let g = std::f32::consts::PI * (3.0 - 5.0f32.sqrt());
    (0..n)
        .map(|i| {
            let y = 1.0 - 2.0 * (i as f32 + 0.5) / n as f32;
            let r = (1.0 - y * y).max(0.0).sqrt();
            let t = g * i as f32;
            [r * t.cos(), y, r * t.sin()]
        })
        .collect()
}

struct Grow<'a> {
    style: Style,
    c: Point3,
    r: f32,
    shoulders: &'a [Collider],
}

impl Grow<'_> {
    fn constrain(&self, p: Point3, s: f32, side: f32) -> Point3 {
        let (c, r) = (self.c, self.r);
        let lift = 0.002 + 0.008 * smoothstep(0.0, 0.06, s);
        let mut p = p;
        let d = sub(p, c);
        let l = length(d);
        if l < r + lift {
            p = add(c, scale(d, (r + lift) / l.max(1e-9)));
        }
        // Below the head: hang outside a neck/face cylinder.
        let y = (p[1] - c[1]) / r;
        if y < 0.2 {
            let h = [p[0] - c[0], 0.0, p[2] - c[2]];
            let hl = length(h);
            let rr = (r + lift) * if y < -1.0 { 0.85 } else { 1.0 };
            if hl < rr {
                let n = if hl > 1e-6 { scale(h, 1.0 / hl) } else { [0.0, 0.0, -1.0] };
                p = [c[0] + n[0] * rr, p[1], c[2] + n[2] * rr];
            }
        }
        // Keep the face clear.
        if (p[2] - c[2]) > 0.25 * r && (p[0] - c[0]).abs() < 0.8 * r && y < 0.35 && self.style != Style::Short {
            p[0] = c[0] + side * 0.8 * r;
        }
        for col in self.shoulders {
            if let Collider::Capsule { a, b, radius } = *col {
                let (q, _) = super::geom::closest_on_seg(p, a, b);
                let d = sub(p, q);
                let l = length(d);
                let rr = radius + 0.004;
                if l < rr {
                    let n = if l > 1e-6 { scale(d, 1.0 / l) } else { [0.0, 0.0, -1.0] };
                    p = add(q, scale(n, rr));
                }
            }
        }
        p
    }

    /// Comb direction at `p` (before gravity), in the tangent plane.
    fn comb(&self, p: Point3, root: Point3, side: f32, jitter: f32) -> Vec3 {
        let (c, r) = (self.c, self.r);
        let n = normalize(sub(p, c));
        let crown = add(c, [0.0, 0.85 * r, -0.35 * r]);
        let away = sub(p, crown);
        let d: Vec3 = match self.style {
            Style::Short => add([0.0, -0.3, -1.0], scale(away, 0.6 / r)),
            Style::Bob | Style::Long => {
                let mut d = scale(away, 1.0 / r);
                if (root[2] - c[2]) > 0.3 * r {
                    d = add(d, [side * 0.8, 0.0, 0.0]);
                }
                d
            }
            Style::CentrePart => {
                add([side, -0.15, -0.15], scale(away, 0.3 / r))
            }
        };
        let d = normalize(sub(d, scale(n, dot(d, n))));
        // Rotate in the tangent plane by the clump jitter.
        let b = cross(n, d);
        let (s, co) = jitter.sin_cos();
        normalize(add(scale(d, co), scale(b, s)))
    }

    fn strand(&self, root: Point3, side: f32, seed: u64, jitter: f32) -> Vec<Point3> {
        let (c, r) = (self.c, self.r);
        let (tip_y, max_len) = match self.style {
            Style::Short => (-10.0, 0.035 + 0.02 * hash(seed)),
            Style::Bob => (-0.78 - 0.06 * hash(seed), 0.40),
            Style::CentrePart => (-2.0 - 0.15 * hash(seed), 0.45),
            Style::Long => (-3.6 - 0.3 * hash(seed), 0.75),
        };
        let ds = 0.008;
        let mut pts = vec![root];
        let mut p = root;
        let mut s = 0.0;
        let mut prev: Option<Vec3> = None;
        while s < max_len && pts.len() < 96 {
            let y = (p[1] - c[1]) / r;
            if y < tip_y {
                break;
            }
            let comb = self.comb(p, root, side, jitter);
            let gw = match self.style {
                Style::Short => 0.15,
                _ => smoothstep(0.55, -0.2, y),
            };
            let mut d = normalize(lerp3(comb, [0.0, -1.0, 0.0], gw));
            if let Some(q) = prev {
                d = normalize(lerp3(q, d, 0.5));
            }
            if s == 0.0 {
                // Lift off the scalp a little at the root.
                let n = normalize(sub(p, c));
                d = normalize(add(d, scale(n, 0.6)));
            }
            let np = self.constrain(add(p, scale(d, ds)), s + ds, side);
            prev = Some(normalize(sub(np, p)));
            s += dist(np, p);
            p = np;
            pts.push(p);
        }
        // Bob: curl the ends inwards a little.
        if self.style == Style::Bob {
            let n = pts.len();
            for (i, q) in pts.iter_mut().enumerate().skip(n.saturating_sub(4)) {
                let k = (i + 4 - n) as f32 / 4.0;
                let h = normalize([c[0] - q[0], 0.0, c[2] - q[2]]);
                *q = add(*q, scale(h, 0.006 * k));
            }
        }
        pts
    }
}

/// Builds a synthetic groom.
pub fn groom(style: Style, opts: &SynthOptions) -> SynthGroom {
    let c: Point3 = [0.0, 1.6, 0.0];
    let r = 0.095;
    let mut head_m = Mesh::uv_sphere(r, opts.head_segments.max(8), (opts.head_segments / 2).max(4));
    for p in head_m.positions_mut() {
        *p = add(*p, c);
    }
    let head = tri_surface(&head_m);
    let coverage: Vec<f32> = head.positions.iter().map(|&p| coverage_of(normalize(sub(p, c)))).collect();
    let parting = (style == Style::CentrePart).then(|| {
        head.positions
            .iter()
            .map(|&p| {
                let n = normalize(sub(p, c));
                if n[0].abs() < 0.06 && n[1] > 0.3 && n[2] > -0.7 {
                    1.0
                } else {
                    0.0
                }
            })
            .collect()
    });
    let scalp = Scalp {
        positions: head.positions.clone(),
        triangles: head.triangles.clone(),
        coverage,
        parting,
        side: None,
        plane: None,
    };
    // Shoulders: a horizontal capsule below the head (clothed in renders).
    let sy = c[1] - 0.26;
    let (sa, sb, sr) = ([c[0] - 0.17, sy, c[2] - 0.01], [c[0] + 0.17, sy, c[2] - 0.01], 0.065);
    let mut cap = Mesh::capsule(sr, 0.34 + 2.0 * sr, 24, 6);
    for p in cap.positions_mut() {
        *p = [p[1] + c[0], p[0] + sy, p[2] + c[2] - 0.01];
    }
    let mut shoulders = tri_surface(&cap);
    // The axis swap mirrors the capsule: flip the winding back.
    for t in &mut shoulders.triangles {
        t.swap(1, 2);
    }
    let colliders = Colliders {
        head: vec![Collider::Sphere { center: c, radius: r * 0.98 }],
        body: vec![Collider::Capsule { a: sa, b: sb, radius: sr }],
    };
    let ss = Surface::new(&scalp.positions, &scalp.triangles);
    // Roots and clump seeds inside the hairline.
    let inside = |n: Vec3| -> bool {
        if coverage_of(n) < 0.97 {
            return false;
        }
        // Centre parting: no roots in the band.
        !(style == Style::CentrePart && n[0].abs() < 0.07 && n[1] > 0.3 && n[2] > -0.7)
    };
    let area_frac = 0.45f32;
    let roots: Vec<Vec3> = fib((opts.strands as f32 / area_frac) as u32).into_iter().filter(|&n| inside(n)).collect();
    let seeds: Vec<Vec3> = fib(((opts.strands / opts.per_clump.max(1)) as f32 / area_frac) as u32)
        .into_iter()
        .filter(|&n| inside(n))
        .collect();
    let mut clump_of: Vec<u32> = Vec::with_capacity(roots.len());
    for &n in &roots {
        let mut best = (f32::INFINITY, 0u32);
        for (k, &s) in seeds.iter().enumerate() {
            let d = dist(n, s);
            if d < best.0 {
                best = (d, k as u32);
            }
        }
        clump_of.push(best.1);
    }
    let g = Grow {
        style,
        c,
        r,
        shoulders: &colliders.body,
    };
    let mut buf = Vec::new();
    // Leaders: each seed grows the clump's shape.
    let leaders: Vec<Vec<Point3>> = seeds
        .iter()
        .enumerate()
        .map(|(k, &n)| {
            let j = (hash(k as u64 * 7 + 3) - 0.5) * 0.5;
            let side = if n[0] >= 0.0 { 1.0 } else { -1.0 };
            g.strand(add(c, scale(n, r)), side, k as u64, j)
        })
        .collect();
    let mut strands = Vec::with_capacity(roots.len());
    for (i, &n) in roots.iter().enumerate() {
        let k = clump_of[i] as usize;
        let p0 = add(c, scale(n, r));
        let h = ss.closest(p0, &mut buf).expect("head");
        let rp = ss.point_at(h.tri, h.bary);
        let j = (hash(k as u64 * 7 + 3) - 0.5) * 0.5 + (hash(i as u64 * 13 + 1) - 0.5) * 0.1;
        // The clump's side (from its seed) so a clump never splits over the face.
        let side = if seeds[k][0] >= 0.0 { 1.0 } else { -1.0 };
        let mut pts = g.strand(rp, side, k as u64 * 31 + i as u64 % 3, j);
        // Clumping: pull towards the leader, more towards the tip.
        let lead = &leaders[k];
        let n_pts = pts.len();
        let mut s = 0.0;
        for q in 1..n_pts {
            s += dist(pts[q], pts[q - 1]);
            let f = q as f32 / (n_pts - 1) as f32;
            let lp = lead[q.min(lead.len() - 1)];
            pts[q] = g.constrain(lerp3(pts[q], lp, 0.65 * f), s, side);
        }
        strands.push(Strand {
            root: Some(StrandRoot { tri: h.tri, bary: h.bary }),
            points: pts,
            width: vec![0.008],
            clump: k as u32,
            kind: "scalp".into(),
        });
    }
    SynthGroom {
        style,
        guides: Guides { strands },
        scalp,
        head,
        shoulders,
        colliders,
        center: c,
        radius: r,
    }
}
