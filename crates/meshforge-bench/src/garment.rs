//! Garments on bodies (README "Garments on bodies"): the procedural dog and
//! its coat, and the per-frame measure of a garment against a collider that
//! deforms (a list of collider poses, one per frame), shared by every
//! garment scene.
//!
//! Inside is decided by the generalised winding number (Jacobson, Kavan and
//! Sorkine-Hornung, SIGGRAPH 2013) of the collider's triangles, summed
//! hierarchically (far clusters as a dipole: Barill, Dickson, Schmidt,
//! Levin and Jacobson, *Fast Winding Numbers for Soups and Clouds*,
//! SIGGRAPH 2018), so it works on open surfaces too (a body with holes at
//! the eyes or seams). On a closed collider the signed-distance test (the
//! one the cloth solver uses) is counted as well, so the two can be seen to
//! agree.

use meshforge::math::{add, cross, length, normalize, scale, sub, Point3};
use meshforge::ops::cloth::ClothCollider;
use meshforge::ops::{boolean, self_intersections, BooleanOp, BooleanOptions};
use meshforge::weights::bvh::Bvh;
use meshforge::Mesh;
use rayon::prelude::*;
use std::collections::HashMap;

// ------------------------------------------------------------ geometry

/// The used vertices and triangles of `m`, compacted (vertex order of the
/// mesh's slots).
pub fn triangles(m: &Mesh) -> (Vec<Point3>, Vec<[u32; 3]>) {
    let raw: Vec<[u32; 3]> = m
        .triangulate()
        .iter()
        .map(|t| t.map(|h| m.from_vertex(h).raw()))
        .collect();
    let mut map = vec![u32::MAX; m.positions().len()];
    let mut pos = Vec::new();
    let tris = raw
        .iter()
        .map(|t| {
            t.map(|v| {
                if map[v as usize] == u32::MAX {
                    map[v as usize] = pos.len() as u32;
                    pos.push(m.positions()[v as usize]);
                }
                map[v as usize]
            })
        })
        .collect();
    (pos, tris)
}

/// True if every edge of `tris` has exactly two triangles.
pub fn is_closed(tris: &[[u32; 3]]) -> bool {
    let mut count: HashMap<(u32, u32), u32> = HashMap::new();
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            *count.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    count.values().all(|&c| c == 2)
}

/// A capsule of radius `r` around the segment `a`-`b`.
fn capsule_between(a: Point3, b: Point3, r: f32, seg: u32, rings: u32) -> Mesh {
    let d = sub(b, a);
    let len = length(d);
    let y = normalize(d);
    let helper = if y[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let x = normalize(cross(helper, y));
    let z = cross(x, y);
    let mid = scale(add(a, b), 0.5);
    let mut m = Mesh::capsule(r, len + 2.0 * r, seg, rings);
    for p in m.positions_mut() {
        let q = *p;
        *p = add(mid, add(scale(x, q[0]), add(scale(y, q[1]), scale(z, q[2]))));
    }
    m
}

/// The dog's legs: hip or shoulder joint (the pivot, inside the torso) and
/// foot, Z up, X forward. Front left, front right, back left, back right.
pub const DOG_LEGS: [(Point3, Point3); 4] = [
    ([0.22, 0.09, 0.47], [0.22, 0.09, 0.06]),
    ([0.22, -0.09, 0.47], [0.22, -0.09, 0.06]),
    ([-0.25, 0.09, 0.47], [-0.25, 0.09, 0.06]),
    ([-0.25, -0.09, 0.47], [-0.25, -0.09, 0.06]),
];
/// Leg radius.
pub const DOG_LEG_R: f32 = 0.05;
/// Torso axis (X) at this height, radius 0.15, from x = -0.32 to 0.30.
pub const DOG_TORSO: (Point3, Point3, f32) = ([-0.32, 0.0, 0.55], [0.30, 0.0, 0.55], 0.15);

/// A dog-like quadruped: capsules for the torso, four legs, neck and head,
/// joined into one closed surface (meshforge's boolean union), with each
/// vertex's leg and weight for posing.
pub struct Dog {
    pub verts: Vec<Point3>,
    pub tris: Vec<[u32; 3]>,
    /// Per vertex: the leg that moves it and how much (0 = the body).
    pub leg: Vec<(u8, f32)>,
}

impl Dog {
    pub fn new() -> Dog {
        let (ta, tb, tr) = DOG_TORSO;
        let mut parts = vec![capsule_between(ta, tb, tr, 32, 8)];
        for (hip, foot) in DOG_LEGS {
            // From inside the torso down to the foot.
            parts.push(capsule_between([hip[0], hip[1], 0.50], foot, DOG_LEG_R, 16, 4));
        }
        parts.push(capsule_between([0.28, 0.0, 0.62], [0.45, 0.0, 0.80], 0.07, 20, 5));
        parts.push(capsule_between([0.42, 0.0, 0.84], [0.62, 0.0, 0.80], 0.09, 24, 6));
        let opts = BooleanOptions { triangulate_all: true, ..Default::default() };
        let mut body = parts[0].clone();
        for p in &parts[1..] {
            body = boolean(&body, p, BooleanOp::Union, &opts).expect("dog union");
        }
        let (verts, tris) = triangles(&body);
        let leg = verts.iter().map(|&p| dog_leg_weight(p)).collect();
        Dog { verts, tris, leg }
    }

    /// The body with leg `k` swung by `angles[k]` radians about Y through
    /// its joint (forward is positive), blended by each vertex's weight.
    pub fn pose(&self, angles: [f32; 4]) -> Vec<Point3> {
        self.verts
            .iter()
            .zip(&self.leg)
            .map(|(&p, &(k, w))| {
                if w == 0.0 {
                    return p;
                }
                let pivot = DOG_LEGS[k as usize].0;
                let (s, c) = angles[k as usize].sin_cos();
                let q = sub(p, pivot);
                // Rotation about +Y by -a: a positive angle moves the foot forward (+X).
                let r = [c * q[0] - s * q[2], q[1], s * q[0] + c * q[2]];
                let moved = add(pivot, r);
                add(p, scale(sub(moved, p), w))
            })
            .collect()
    }
}

impl Default for Dog {
    fn default() -> Self {
        Dog::new()
    }
}

/// Leg and weight of a body point: on a leg (within its radius and a
/// centimetre of its axis, below the joint), full weight from 8 cm under
/// the joint, fading to 0 at the joint (the torso does not move).
fn dog_leg_weight(p: Point3) -> (u8, f32) {
    for (k, (hip, _)) in DOG_LEGS.iter().enumerate() {
        let dx = p[0] - hip[0];
        let dy = p[1] - hip[1];
        if (dx * dx + dy * dy).sqrt() <= DOG_LEG_R + 0.01 && p[2] < hip[2] {
            let t = ((hip[2] - p[2]) / 0.08).clamp(0.0, 1.0);
            return (k as u8, t * t * (3.0 - 2.0 * t));
        }
    }
    (0, 0.0)
}

/// Trot: front left and back right forward while the other two go back,
/// one full stride over `frames` frames, `amp` radians at most.
pub fn trot(f: u32, frames: u32, amp: f32) -> [f32; 4] {
    let s = amp * (2.0 * std::f32::consts::PI * f as f32 / frames as f32).sin();
    [s, -s, -s, s]
}

/// The coat: a tube around the torso (radius `r`, axis at height `z`,
/// from x = -0.30 to 0.30, `seg` around, `rings` along), open at both
/// ends, with a hole round each leg where it passes through the tube's
/// underside. Returns vertices, quads (compacted) and the pins: the top
/// quarter of the front (neck) ring.
pub fn dog_coat(r: f32, z: f32, seg: u32, rings: u32) -> (Vec<Point3>, Vec<Vec<u32>>, Vec<u32>) {
    let (x0, x1) = (-0.30f32, 0.30f32);
    let mut v = Vec::new();
    for j in 0..=rings {
        let x = x0 + (x1 - x0) * j as f32 / rings as f32;
        for i in 0..seg {
            let a = 2.0 * std::f32::consts::PI * i as f32 / seg as f32;
            // a = 0 at the top, going round towards +Y.
            v.push([x, r * a.sin(), z + r * a.cos()]);
        }
    }
    let id = |j: u32, i: u32| j * seg + (i % seg);
    let mut faces: Vec<Vec<u32>> = Vec::new();
    for j in 0..rings {
        for i in 0..seg {
            let q = [id(j, i), id(j, i + 1), id(j + 1, i + 1), id(j + 1, i)];
            let c = q.iter().fold([0.0f32; 3], |s, &k| add(s, scale(v[k as usize], 0.25)));
            let hole = c[2] < z
                && DOG_LEGS.iter().any(|(hip, _)| {
                    let (dx, dy) = (c[0] - hip[0], c[1] - hip[1]);
                    (dx * dx + dy * dy).sqrt() < DOG_LEG_R + 0.035
                });
            if !hole {
                faces.push(q.to_vec());
            }
        }
    }
    // Compact (holes can leave unused vertices; none here, but be safe).
    let mut map = vec![u32::MAX; v.len()];
    let mut out = Vec::new();
    for f in &mut faces {
        for k in f.iter_mut() {
            if map[*k as usize] == u32::MAX {
                map[*k as usize] = out.len() as u32;
                out.push(v[*k as usize]);
            }
            *k = map[*k as usize];
        }
    }
    let front = rings;
    let pins = (0..seg)
        .filter(|&i| {
            let a = 2.0 * std::f32::consts::PI * i as f32 / seg as f32;
            a.cos() > std::f32::consts::FRAC_1_SQRT_2 - 1e-4
        })
        .map(|i| map[id(front, i) as usize])
        .filter(|&k| k != u32::MAX)
        .collect();
    (out, faces, pins)
}

// ------------------------------------------------------ winding number

struct WNode {
    /// Triangles `lo..hi` of the tree's order.
    lo: u32,
    hi: u32,
    /// Children (0 = leaf).
    kids: [u32; 2],
    /// Area-weighted centroid, area vector (sum of area x unit normal)
    /// and radius of a ball round the centroid holding every corner.
    c: [f64; 3],
    an: [f64; 3],
    r: f64,
}

/// Generalised winding numbers of a triangle soup, summed over a tree:
/// clusters farther than `BETA` radii are one dipole (their area vector at
/// their centroid), nearer ones exactly (Van Oosterom and Strackee).
pub struct WindingTree<'a> {
    pos: &'a [Point3],
    tris: &'a [[u32; 3]],
    order: Vec<u32>,
    nodes: Vec<WNode>,
}

const BETA: f64 = 2.5;
const LEAF: usize = 8;

fn f64v(p: Point3) -> [f64; 3] {
    [p[0] as f64, p[1] as f64, p[2] as f64]
}
fn d3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn s3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

impl<'a> WindingTree<'a> {
    pub fn new(pos: &'a [Point3], tris: &'a [[u32; 3]]) -> WindingTree<'a> {
        let cen: Vec<[f64; 3]> = tris
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| f64v(pos[i as usize]));
                [0, 1, 2].map(|k| (a[k] + b[k] + c[k]) / 3.0)
            })
            .collect();
        let mut w = WindingTree { pos, tris, order: (0..tris.len() as u32).collect(), nodes: Vec::new() };
        if !tris.is_empty() {
            w.build(0, tris.len(), &cen);
        }
        w
    }

    fn build(&mut self, lo: usize, hi: usize, cen: &[[f64; 3]]) -> u32 {
        let at = self.nodes.len() as u32;
        let (mut area, mut c, mut an) = (0.0f64, [0.0f64; 3], [0.0f64; 3]);
        let (mut mn, mut mx) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for &t in &self.order[lo..hi] {
            let [a, b, cc] = self.tris[t as usize].map(|i| f64v(self.pos[i as usize]));
            let e1 = s3(b, a);
            let e2 = s3(cc, a);
            let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
            let ar = 0.5 * d3(n, n).sqrt();
            area += ar;
            for k in 0..3 {
                an[k] += 0.5 * n[k];
                c[k] += ar * cen[t as usize][k];
                mn[k] = mn[k].min(cen[t as usize][k]);
                mx[k] = mx[k].max(cen[t as usize][k]);
            }
        }
        if area > 0.0 {
            c = c.map(|x| x / area);
        } else {
            c = [0, 1, 2].map(|k| 0.5 * (mn[k] + mx[k]));
        }
        let mut r = 0.0f64;
        for &t in &self.order[lo..hi] {
            for i in self.tris[t as usize] {
                let q = s3(f64v(self.pos[i as usize]), c);
                r = r.max(d3(q, q).sqrt());
            }
        }
        self.nodes.push(WNode { lo: lo as u32, hi: hi as u32, kids: [0, 0], c, an, r });
        if hi - lo > LEAF {
            let ax = (0..3).max_by(|&a, &b| (mx[a] - mn[a]).total_cmp(&(mx[b] - mn[b]))).unwrap();
            let mid = (lo + hi) / 2;
            self.order[lo..hi].select_nth_unstable_by(mid - lo, |&x, &y| cen[x as usize][ax].total_cmp(&cen[y as usize][ax]));
            let a = self.build(lo, mid, cen);
            let b = self.build(mid, hi, cen);
            self.nodes[at as usize].kids = [a, b];
        }
        at
    }

    fn exact(&self, p: [f64; 3], t: u32) -> f64 {
        let [a, b, c] = self.tris[t as usize].map(|i| s3(f64v(self.pos[i as usize]), p));
        let (la, lb, lc) = (d3(a, a).sqrt(), d3(b, b).sqrt(), d3(c, c).sqrt());
        let det = a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0]);
        let den = la * lb * lc + d3(a, b) * lc + d3(b, c) * la + d3(c, a) * lb;
        2.0 * det.atan2(den)
    }

    /// Winding number of `p` (about 1 inside a closed outward surface, 0
    /// outside).
    pub fn winding(&self, p: Point3) -> f64 {
        if self.nodes.is_empty() {
            return 0.0;
        }
        let p = f64v(p);
        let mut sum = 0.0;
        let mut stack = vec![0u32];
        while let Some(n) = stack.pop() {
            let nd = &self.nodes[n as usize];
            let d = s3(nd.c, p);
            let dist = d3(d, d).sqrt();
            if dist > BETA * nd.r {
                sum += d3(nd.an, d) / (dist * dist * dist);
            } else if nd.kids[0] == 0 {
                for &t in &self.order[nd.lo as usize..nd.hi as usize] {
                    sum += self.exact(p, t);
                }
            } else {
                stack.extend(nd.kids);
            }
        }
        sum / (4.0 * std::f64::consts::PI)
    }

    /// Brute force (every triangle exactly), for tests.
    pub fn winding_exact(&self, p: Point3) -> f64 {
        let p = f64v(p);
        (0..self.tris.len() as u32).map(|t| self.exact(p, t)).sum::<f64>() / (4.0 * std::f64::consts::PI)
    }
}

// ------------------------------------------------------------- measure

/// One frame of a garment against its collider.
#[derive(Clone, Debug, Default)]
pub struct GarmentFrame {
    /// Garment vertices inside the collider by winding number (> 0.5).
    pub inside: usize,
    /// Deepest of them: distance to the collider's surface (m).
    pub depth: f32,
    /// Inside by signed distance to the closest surface point (the
    /// solver's test), only on a closed collider.
    pub inside_sd: Option<usize>,
    /// Largest edge stretch over the rest length (0.01 = 1 %).
    pub max_strain: f32,
    /// Crossing face pairs of the garment, on the frames measured.
    pub self_x: Option<usize>,
}

/// Measures every frame: `frames[f]` the garment's vertices and
/// `collider[f]` the collider's (triangles `col_tris`, the same every
/// frame). Self-crossings on every `self_x_every`-th frame and the last.
pub fn measure_frames(
    cloth_rest: &[Point3],
    cloth_faces: &[Vec<u32>],
    frames: &[Vec<Point3>],
    col_tris: &[[u32; 3]],
    collider: &[Vec<Point3>],
    self_x_every: usize,
) -> Vec<GarmentFrame> {
    assert_eq!(frames.len(), collider.len(), "one collider pose per frame");
    let closed = is_closed(col_tris);
    let mut edges: Vec<(u32, u32)> = cloth_faces
        .iter()
        .flat_map(|f| (0..f.len()).map(move |k| (f[k].min(f[(k + 1) % f.len()]), f[k].max(f[(k + 1) % f.len()]))))
        .collect();
    edges.sort_unstable();
    edges.dedup();
    let rest: Vec<f32> = edges.iter().map(|&(a, b)| length(sub(cloth_rest[b as usize], cloth_rest[a as usize]))).collect();
    let mut cloth = Mesh::from_polygons(cloth_rest, cloth_faces).expect("garment mesh");
    let last = frames.len() - 1;
    frames
        .iter()
        .zip(collider)
        .enumerate()
        .map(|(f, (x, cp))| {
            let wt = WindingTree::new(cp, col_tris);
            let bvh = Bvh::new(cp, col_tris);
            let sd = closed.then(|| ClothCollider::from_triangles(cp.clone(), col_tris.to_vec()).expect("collider"));
            let per: Vec<(bool, f32, bool)> = x
                .par_iter()
                .map(|&p| {
                    let ins = wt.winding(p).abs() > 0.5;
                    let depth = if ins { bvh.closest_point(p, f32::INFINITY).map_or(0.0, |h| h.dist2.sqrt()) } else { 0.0 };
                    let ins_sd = sd.as_ref().is_some_and(|c| c.query(p, f32::INFINITY).is_some_and(|h| h.signed_distance < 0.0));
                    (ins, depth, ins_sd)
                })
                .collect();
            let max_strain = edges
                .iter()
                .zip(&rest)
                .map(|(&(a, b), &r)| length(sub(x[b as usize], x[a as usize])) / r - 1.0)
                .fold(f32::NEG_INFINITY, f32::max);
            let self_x = (f % self_x_every.max(1) == 0 || f == last).then(|| {
                cloth.positions_mut().copy_from_slice(x);
                self_intersections(&cloth, 1 << 20).count
            });
            GarmentFrame {
                inside: per.iter().filter(|q| q.0).count(),
                depth: per.iter().map(|q| q.1).fold(0.0, f32::max),
                inside_sd: closed.then(|| per.iter().filter(|q| q.2).count()),
                max_strain,
                self_x,
            }
        })
        .collect()
}

/// Peak resident set of this process so far (MiB), from /proc (Linux).
pub fn peak_rss_mib() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let l = s.lines().find(|l| l.starts_with("VmHWM:"))?;
    let kb: f64 = l.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb / 1024.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dog_is_one_closed_surface_and_only_its_legs_move() {
        let d = Dog::new();
        assert!(is_closed(&d.tris), "the union is closed");
        assert!(ClothCollider::from_triangles(d.verts.clone(), d.tris.clone()).unwrap().is_closed());
        let p = d.pose([0.4, -0.4, -0.4, 0.4]);
        for ((a, b), &(_, w)) in d.verts.iter().zip(&p).zip(&d.leg) {
            if w == 0.0 {
                assert_eq!(a, b);
            }
            // Nothing above the joints moves.
            if a[2] >= 0.47 {
                assert_eq!(a, b);
            }
        }
        // A front-left foot point went forward.
        let foot = d.verts.iter().position(|q| q[2] < 0.03 && q[0] > 0.0 && q[1] > 0.0).unwrap();
        assert!(p[foot][0] > d.verts[foot][0] + 0.1);
    }

    #[test]
    fn tree_winding_matches_brute_force() {
        let d = Dog::new();
        let w = WindingTree::new(&d.verts, &d.tris);
        let mut s = 7u64;
        let mut rnd = || {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (s >> 40) as f32 / (1u64 << 24) as f32
        };
        let mut agree = 0;
        for _ in 0..400 {
            let p = [rnd() * 1.2 - 0.45, rnd() * 0.5 - 0.25, rnd() * 1.0];
            let (a, b) = (w.winding(p), w.winding_exact(p));
            assert!((a - b).abs() < 0.02, "at {p:?}: tree {a}, exact {b}");
            agree += ((a > 0.5) == (b > 0.5)) as usize;
        }
        assert_eq!(agree, 400);
        // A torso point is inside, a point above the back outside.
        assert!(w.winding([0.0, 0.0, 0.55]) > 0.99);
        assert!(w.winding([0.0, 0.0, 0.75]).abs() < 0.01);
    }

    #[test]
    fn open_surface_inside_still_counts() {
        // The dog with its head's triangles removed: open, but a torso
        // point is still inside by winding number.
        let d = Dog::new();
        let tris: Vec<[u32; 3]> = d.tris.iter().copied().filter(|t| t.iter().all(|&i| d.verts[i as usize][0] < 0.5)).collect();
        assert!(!is_closed(&tris));
        let w = WindingTree::new(&d.verts, &tris);
        assert!(w.winding([0.0, 0.0, 0.55]) > 0.9);
        let x = vec![vec![[0.0, 0.0, 0.55], [0.0, 0.0, 0.9]]];
        let f = measure_frames(&x[0], &[vec![0, 1, 1]], &x, &tris, &[d.verts.clone()], 1);
        assert_eq!(f[0].inside, 1);
        assert!(f[0].inside_sd.is_none());
    }

    #[test]
    fn coat_has_leg_holes_and_neck_pins() {
        let (v, f, pins) = dog_coat(0.19, 0.58, 64, 32);
        assert!(f.len() < 64 * 32, "holes cut");
        assert!(!pins.is_empty());
        for &p in &pins {
            assert!(v[p as usize][0] > 0.29 && v[p as usize][2] > 0.58 + 0.19 * 0.7);
        }
        // No coat vertex starts inside the dog.
        let d = Dog::new();
        let fr = measure_frames(&v, &f, &[v.clone()], &d.tris, &[d.verts.clone()], 1);
        assert_eq!(fr[0].inside, 0);
        assert_eq!(fr[0].inside_sd, Some(0));
    }
}
