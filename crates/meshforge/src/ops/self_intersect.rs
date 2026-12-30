//! Self-intersection check: faces of one mesh that pass through each other.
//!
//! The mesh is triangulated, a sweep along x over the triangles' boxes gives
//! candidate pairs (overlapping boxes), and each pair of triangles that share no vertex is
//! tested in f64: an edge of one must cross the other's plane and pierce its
//! interior by a clear margin (`1e-5 × diagonal`), so touching and coplanar
//! contact do not count. Pairs from the same face are skipped.
//!
//! Work is capped: at most `max_triangles` triangles are tested as the
//! "probe" side (spread evenly over the mesh), each against every triangle
//! whose box it overlaps. [`SelfIntersections::complete`] says whether
//! every triangle was probed.
//!
//! Pairs are also split by connected shell: two faces of different shells
//! crossing are overlapping parts (kitbashed pieces joined into one
//! object, normal in game props); two faces of one shell crossing are a
//! surface passing through itself (an unclamped bevel, a folded inset).

use crate::math::Point3;
use crate::mesh::Mesh;

/// Result of [`self_intersections`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelfIntersections {
    /// Distinct crossing face pairs found (both kinds below).
    pub count: usize,
    /// Up to 16 example face pairs (lower id first).
    pub pairs: Vec<[u32; 2]>,
    /// Of `count`, pairs whose faces belong to one connected shell (the
    /// surface crosses itself).
    pub within_shell: usize,
    /// Up to 16 of them.
    pub within_shell_pairs: Vec<[u32; 2]>,
    /// Of `count`, pairs whose faces belong to different shells
    /// (overlapping parts).
    pub between_shells: usize,
    /// Up to 16 of them.
    pub between_shell_pairs: Vec<[u32; 2]>,
    /// Triangles probed.
    pub probed: usize,
    /// Triangles in the mesh.
    pub triangles: usize,
    /// True if every triangle was probed (the count is exact).
    pub complete: bool,
}

type P = [f64; 3];

fn sub(p: P, q: P) -> P {
    [p[0] - q[0], p[1] - q[1], p[2] - q[2]]
}
fn cross(u: P, v: P) -> P {
    [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ]
}
fn dot(u: P, v: P) -> f64 {
    u[0] * v[0] + u[1] * v[1] + u[2] * v[2]
}

/// True if an edge of `s` passes through the interior of `t` by more than
/// `eps`.
fn edge_pierces(t: [P; 3], s: [P; 3], eps: f64) -> bool {
    pierce_point(t, s, eps).is_some()
}

/// Where the first edge of `s` that passes through the interior of `t` by
/// more than `eps` crosses `t`'s plane (see [`edge_pierces`]).
pub(crate) fn pierce_point(t: [P; 3], s: [P; 3], eps: f64) -> Option<P> {
    let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
    let nl = dot(n, n).sqrt();
    if nl < 1e-18 {
        return None;
    }
    for i in 0..3 {
        let (p, q) = (s[i], s[(i + 1) % 3]);
        let dp = dot(n, sub(p, t[0])) / nl;
        let dq = dot(n, sub(q, t[0])) / nl;
        if !((dp > eps && dq < -eps) || (dp < -eps && dq > eps)) {
            continue;
        }
        let x = dp / (dp - dq);
        let r = [
            p[0] + x * (q[0] - p[0]),
            p[1] + x * (q[1] - p[1]),
            p[2] + x * (q[2] - p[2]),
        ];
        let inside = (0..3).all(|k| {
            let e = sub(t[(k + 1) % 3], t[k]);
            let c = cross(e, sub(r, t[k]));
            let el = dot(e, e).sqrt();
            dot(c, n) / (nl * el.max(1e-30)) > eps
        });
        if inside {
            return Some(r);
        }
    }
    None
}

/// Entries of the list that face pairs are counted from, 8 bytes each; a pair
/// has one for each two triangles that cross. A mesh with more (thousands of
/// parts at one place have a number of pairs that grows with their square) is
/// counted face by face instead, and so is one whose list the system has no
/// memory for. Both give the same result, and counting needs memory for the
/// mesh only, but takes 1.6 to 1.9 times as long, or up to 2.5 times with the
/// list that was begun. The list never takes more than 96 MB, while it moves
/// for the last time; 12 MB with 32-bit addresses.
const MAX_LISTED: usize = if cfg!(target_pointer_width = "64") {
    1 << 23
} else {
    1 << 20
};

/// The triangles of a mesh, sorted by where their boxes begin in x.
struct Sweep<'a> {
    tris: Vec<[u32; 3]>,
    /// Of each triangle; ascending.
    face: Vec<u32>,
    pos: &'a [Point3],
    eps: f64,
    boxes: Vec<([f32; 3], [f32; 3])>,
    order: Vec<u32>,
    rank: Vec<usize>,
    /// Every `step`-th triangle is a probe.
    step: usize,
    /// Size in x of the widest box.
    max_w: f32,
}

impl Sweep<'_> {
    fn tri(&self, i: usize) -> [P; 3] {
        self.tris[i].map(|v| self.pos[v as usize].map(f64::from))
    }

    /// Whether triangles `i` and `j` count as crossing.
    fn cross(&self, i: usize, j: usize) -> bool {
        if j == i || self.face[j] == self.face[i] {
            return false;
        }
        let ((mn, mx), (bn, bx)) = (self.boxes[i], self.boxes[j]);
        if (0..3).any(|k| bn[k] > mx[k] || bx[k] < mn[k]) {
            return false;
        }
        if self.tris[j].iter().any(|v| self.tris[i].contains(v)) {
            return false;
        }
        let (a, b) = (self.tri(i), self.tri(j));
        edge_pierces(a, b, self.eps) || edge_pierces(b, a, self.eps)
    }

    /// A triangle whose box begins before this has one that ends before
    /// triangle `i`'s box.
    fn cut(&self, i: usize) -> f64 {
        let x = self.boxes[i].0[0];
        if self.step > 1 {
            f64::from(x - self.max_w)
        } else {
            f64::from(x) - f64::from(self.max_w) * (1.0 + 1e-6)
        }
    }

    /// Triangles that cross `i` and come after it in the order; with `back`,
    /// also those before it, as far back as the widest box can reach.
    fn partners(&self, i: usize, back: bool, mut found: impl FnMut(usize)) {
        let mx = self.boxes[i].1[0];
        for &j in &self.order[self.rank[i] + 1..] {
            if self.boxes[j as usize].0[0] > mx {
                break;
            }
            if self.cross(i, j as usize) {
                found(j as usize);
            }
        }
        if back {
            let cut = self.cut(i);
            for &j in self.order[..self.rank[i]].iter().rev() {
                if f64::from(self.boxes[j as usize].0[0]) < cut {
                    break;
                }
                if self.cross(i, j as usize) {
                    found(j as usize);
                }
            }
        }
    }

    /// Whether a probe among the triangles of face `g` crosses face `f`
    /// (the triangles `of`).
    fn found_from(&self, g: u32, of: std::ops::Range<usize>) -> bool {
        let first = self.face.partition_point(|&x| x < g);
        (first..self.face.len())
            .take_while(|&b| self.face[b] == g)
            .filter(|b| b % self.step == 0)
            .any(|b| {
                of.clone().any(|a| {
                    (self.rank[a] > self.rank[b] || f64::from(self.boxes[a].0[0]) >= self.cut(b))
                        && self.cross(b, a)
                })
            })
    }

    /// The distinct face pairs, sorted; `None` if a list of them, with
    /// repeats, would grow past `most` or there is no memory for it.
    fn listed(&self, most: usize) -> Option<Vec<[u32; 2]>> {
        let mut found: Vec<[u32; 2]> = Vec::new();
        let mut full = false;
        for i in (0..self.tris.len()).step_by(self.step) {
            // When every triangle is a probe, each pair is met from its
            // lower-ranked side.
            self.partners(i, self.step > 1, |j| {
                if found.len() == found.capacity() && !full {
                    // Twice the room, but none past `most`.
                    let more = found.len().max(1024).min(most - found.len());
                    full = more == 0 || found.try_reserve_exact(more).is_err();
                }
                if !full {
                    let (f, g) = (self.face[i], self.face[j]);
                    found.push([f.min(g), f.max(g)]);
                }
            });
            if full {
                return None;
            }
        }
        found.sort_unstable();
        found.dedup();
        Some(found)
    }

    /// Calls `pair` once for each distinct face pair, in no special order.
    fn by_face(&self, mut pair: impl FnMut([u32; 2])) {
        let mut with: Vec<u32> = Vec::new();
        let mut start = 0;
        while start < self.tris.len() {
            let f = self.face[start];
            let end = start + self.face[start..].partition_point(|&x| x <= f);
            with.clear();
            for i in start..end {
                if i % self.step == 0 {
                    let n = with.len();
                    self.partners(i, true, |j| with.push(self.face[j]));
                    // Each once: a face here has a short list again.
                    if with.len() > n && n > 0 {
                        with.sort_unstable();
                        with.dedup();
                    }
                }
            }
            with.sort_unstable();
            with.dedup();
            for &g in &with {
                // A pair can be met from both faces: it counts from the
                // lower one, or from the only one with a probe that meets it.
                if g > f {
                    pair([f, g]);
                } else if self.step > 1 && !self.found_from(g, start..end) {
                    pair([g, f]);
                }
            }
            start = end;
        }
    }
}

/// Adds `p` to the up to 16 lowest pairs in `list` (sorted).
fn keep_lowest(list: &mut Vec<[u32; 2]>, p: [u32; 2]) {
    let at = list.partition_point(|&x| x < p);
    if at < 16 {
        list.truncate(15);
        list.insert(at, p);
    }
}

/// Numbers in the order that `f32::total_cmp` gives.
fn in_order(x: f32) -> u32 {
    let b = x.to_bits();
    if b >> 31 == 1 {
        !b
    } else {
        b | (1 << 31)
    }
}

/// Finds faces of `m` that pass through each other (see the module docs).
pub fn self_intersections(m: &Mesh, max_triangles: usize) -> SelfIntersections {
    count_pairs(m, max_triangles, MAX_LISTED)
}

fn count_pairs(m: &Mesh, max_triangles: usize, max_listed: usize) -> SelfIntersections {
    let ht = m.triangulate();
    let tris: Vec<[u32; 3]> = ht
        .iter()
        .map(|t| t.map(|h| m.from_vertex(h).raw()))
        .collect();
    let face: Vec<u32> = ht
        .iter()
        .map(|t| m.face(t[0]).map_or(u32::MAX, |f| f.raw()))
        .collect();
    drop(ht);
    let mut out = SelfIntersections {
        triangles: tris.len(),
        ..Default::default()
    };
    if tris.len() < 2 {
        out.complete = true;
        return out;
    }
    debug_assert!(face.is_sorted());
    let pos: &[Point3] = m.positions();
    let diag = m
        .bounding_box()
        .map_or(1.0, |b| crate::math::length(b.size()) as f64);
    // Boxes, and the triangles sorted by box min x (sweep and prune).
    let boxes: Vec<([f32; 3], [f32; 3])> = tris
        .iter()
        .map(|t| {
            let (mut mn, mut mx) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for &v in t {
                let q = pos[v as usize];
                for k in 0..3 {
                    mn[k] = mn[k].min(q[k]);
                    mx[k] = mx[k].max(q[k]);
                }
            }
            (mn, mx)
        })
        .collect();
    // As pairs of numbers: the sort that the list of pairs has already.
    let mut keys: Vec<[u32; 2]> = (0u32..)
        .zip(&boxes)
        .map(|(i, b)| [in_order(b.0[0]), i])
        .collect();
    keys.sort_unstable();
    let order: Vec<u32> = keys.iter().map(|k| k[1]).collect();
    drop(keys);
    let mut rank = vec![0usize; tris.len()];
    for (r, &t) in order.iter().enumerate() {
        rank[t as usize] = r;
    }
    let sweep = Sweep {
        max_w: boxes.iter().map(|b| b.1[0] - b.0[0]).fold(0.0f32, f32::max),
        step: tris.len().div_ceil(max_triangles.max(1)).max(1),
        eps: diag * 1e-5,
        tris,
        face,
        pos,
        boxes,
        order,
        rank,
    };
    out.complete = sweep.step == 1;
    out.probed = sweep.tris.len().div_ceil(sweep.step);
    let listed = sweep.listed(max_listed);
    if listed.as_ref().is_some_and(Vec::is_empty) {
        return out;
    }
    let (shell, _) = m.shell_ids();
    let sh = |f: u32| shell.get(f as usize).copied();
    let mut add = |p: [u32; 2]| {
        out.count += 1;
        keep_lowest(&mut out.pairs, p);
        let (n, list) = if sh(p[0]) == sh(p[1]) {
            (&mut out.within_shell, &mut out.within_shell_pairs)
        } else {
            (&mut out.between_shells, &mut out.between_shell_pairs)
        };
        *n += 1;
        keep_lowest(list, p);
    };
    match listed {
        Some(found) => found.into_iter().for_each(add),
        None => sweep.by_face(&mut add),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_and_crossing_meshes() {
        let c = Mesh::cube(1.0);
        let r = self_intersections(&c, 10_000);
        assert_eq!((r.count, r.complete), (0, true));
        // Two cubes in one mesh, overlapping: their faces cross.
        let mut b = Mesh::cube(1.0);
        for p in b.positions_mut() {
            p[0] += 0.5;
            p[1] += 0.3;
        }
        let j = crate::ops::join_meshes(&[&c, &b]).unwrap();
        let r = self_intersections(&j, 10_000);
        assert!(r.count > 0, "{r:?}");
        assert!(!r.pairs.is_empty());
        // ... and they are two shells: overlapping parts, not a surface
        // crossing itself.
        assert_eq!((r.between_shells, r.within_shell), (r.count, 0), "{r:?}");
        assert!(!r.between_shell_pairs.is_empty());
        // Touching (shared plane) does not count.
        let mut t = Mesh::cube(1.0);
        for p in t.positions_mut() {
            p[0] += 1.0;
        }
        let j = crate::ops::join_meshes(&[&c, &t]).unwrap();
        assert_eq!(self_intersections(&j, 10_000).count, 0);
        // A cap probes fewer triangles and says so.
        let s = Mesh::uv_sphere(1.0, 64, 32);
        let r = self_intersections(&s, 100);
        assert!(!r.complete && r.probed <= 100 && r.count == 0, "{r:?}");
    }

    #[test]
    fn numbers_in_order() {
        let v = [
            -f32::NAN,
            f32::NAN,
            -f32::INFINITY,
            f32::MIN,
            -1.5,
            -1.0,
            -1e-40,
            -0.0,
            0.0,
            1e-40,
            1.0,
            1.5,
            f32::MAX,
            f32::INFINITY,
        ];
        for a in v {
            for b in v {
                assert_eq!(in_order(a).cmp(&in_order(b)), a.total_cmp(&b), "{a} {b}");
            }
        }
    }

    /// The check of meshforge 0.7.1, which lists every pair to count them.
    fn as_in_071(m: &Mesh, max_triangles: usize) -> SelfIntersections {
        let ht = m.triangulate();
        let tris: Vec<[u32; 3]> = ht
            .iter()
            .map(|t| t.map(|h| m.from_vertex(h).raw()))
            .collect();
        let face: Vec<u32> = ht
            .iter()
            .map(|t| m.face(t[0]).map_or(u32::MAX, |f| f.raw()))
            .collect();
        let mut out = SelfIntersections {
            triangles: tris.len(),
            ..Default::default()
        };
        if tris.len() < 2 {
            out.complete = true;
            return out;
        }
        let pos: &[Point3] = m.positions();
        let diag = m
            .bounding_box()
            .map_or(1.0, |b| crate::math::length(b.size()) as f64);
        let eps = diag * 1e-5;
        // Boxes, and the triangles sorted by box min x (sweep and prune).
        let boxes: Vec<([f32; 3], [f32; 3])> = tris
            .iter()
            .map(|t| {
                let (mut mn, mut mx) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
                for &v in t {
                    let q = pos[v as usize];
                    for k in 0..3 {
                        mn[k] = mn[k].min(q[k]);
                        mx[k] = mx[k].max(q[k]);
                    }
                }
                (mn, mx)
            })
            .collect();
        let mut order: Vec<u32> = (0..tris.len() as u32).collect();
        order.sort_unstable_by(|&a, &b| boxes[a as usize].0[0].total_cmp(&boxes[b as usize].0[0]));
        let mut rank = vec![0usize; tris.len()];
        for (r, &t) in order.iter().enumerate() {
            rank[t as usize] = r;
        }
        let max_w = boxes.iter().map(|b| b.1[0] - b.0[0]).fold(0.0f32, f32::max);
        let step = tris.len().div_ceil(max_triangles.max(1)).max(1);
        out.complete = step == 1;
        let mut found: Vec<[u32; 2]> = Vec::new();
        let tri = |i: usize| tris[i].map(|v| pos[v as usize].map(f64::from));
        for i in (0..tris.len()).step_by(step) {
            out.probed += 1;
            let t = tris[i];
            let (mn, mx) = boxes[i];
            let a = tri(i);
            let mut check = |j: usize| {
                if j == i || face[j] == face[i] {
                    return;
                }
                let (bn, bx) = boxes[j];
                if (0..3).any(|k| bn[k] > mx[k] || bx[k] < mn[k]) {
                    return;
                }
                let u = tris[j];
                if u.iter().any(|v| t.contains(v)) {
                    return;
                }
                let b = tri(j);
                if edge_pierces(a, b, eps) || edge_pierces(b, a, eps) {
                    found.push([face[i].min(face[j]), face[i].max(face[j])]);
                }
            };
            // Boxes overlapping i's in x that come after it in the order (min x
            // up to i's max x). When every triangle is probed, each pair is met
            // from its lower-ranked side; when sampling, also look back as far as
            // the widest box can reach.
            for &j in &order[rank[i] + 1..] {
                if boxes[j as usize].0[0] > mx[0] {
                    break;
                }
                check(j as usize);
            }
            if !out.complete {
                for &j in order[..rank[i]].iter().rev() {
                    if boxes[j as usize].0[0] < mn[0] - max_w {
                        break;
                    }
                    check(j as usize);
                }
            }
        }
        found.sort_unstable();
        found.dedup();
        out.count = found.len();
        if !found.is_empty() {
            let (shell, _) = m.shell_ids();
            let sh = |f: u32| shell.get(f as usize).copied();
            for &p in &found {
                if sh(p[0]) == sh(p[1]) {
                    out.within_shell += 1;
                    if out.within_shell_pairs.len() < 16 {
                        out.within_shell_pairs.push(p);
                    }
                } else {
                    out.between_shells += 1;
                    if out.between_shell_pairs.len() < 16 {
                        out.between_shell_pairs.push(p);
                    }
                }
            }
        }
        found.truncate(16);
        out.pairs = found;
        out
    }

    /// Listed, face by face or as 0.7.1 did it: the same numbers and the
    /// same examples, with every triangle a probe and with some.
    #[test]
    fn counted_by_face_is_the_same() {
        let mut state = 5u64;
        let mut below = |n: usize| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize % n
        };
        let (mut crossed, mut within, mut sampled) = (0, 0, 0);
        for round in 0..if cfg!(debug_assertions) { 60 } else { 600 } {
            let spread = [0usize, 1, 10, 40][below(4)];
            let parts: Vec<Mesh> = (0..2 + below(12))
                .map(|_| {
                    let mut m = match below(5) {
                        0 => Mesh::cube(1.0),
                        1 => Mesh::uv_sphere(0.6, 3 + below(9) as u32, 2 + below(6) as u32),
                        // Caps with many corners.
                        2 => Mesh::cylinder(0.5, 1.0, 3 + below(20) as u32, true),
                        3 => Mesh::grid(1 + below(4) as u32, 1 + below(4) as u32, 2.0, 2.0),
                        // A long, thin one.
                        _ => {
                            let mut m = Mesh::cube(0.2);
                            for p in m.positions_mut() {
                                p[0] *= 60.0;
                            }
                            m
                        }
                    };
                    let mut by = || below(spread + 1) as f32 * 0.13;
                    let d = [by(), by(), by()];
                    let (a, b) = (below(2) == 0, below(3) == 0);
                    for (k, p) in m.positions_mut().iter_mut().enumerate() {
                        if a {
                            // Turned, and with faces that are not flat.
                            *p = [0.8 * p[0] - 0.6 * p[2], p[1], 0.6 * p[0] + 0.8 * p[2]];
                        }
                        if b && k % 5 == 0 {
                            // Folded through itself.
                            p[k % 3] = -p[k % 3] * 1.5;
                        }
                        for k in 0..3 {
                            p[k] += d[k];
                        }
                    }
                    m
                })
                .collect();
            let m = crate::ops::join_meshes(&parts.iter().collect::<Vec<_>>()).unwrap();
            let n = m.triangulate().len();
            for most in [usize::MAX, n - 1, n / 2, n / 7 + 1, 3] {
                let want = as_in_071(&m, most);
                // All in the list, not all of them (or just), none.
                for listed in [usize::MAX, want.count, want.count / 2, 0] {
                    let got = count_pairs(&m, most, listed);
                    assert_eq!(got, want, "round {round}, {most} probes, {listed} listed");
                }
                crossed += want.count;
                within += want.within_shell;
                sampled += usize::from(!want.complete && want.count > 16);
            }
        }
        assert!(
            crossed > 1000 && within > 100 && sampled > 20,
            "{crossed} {within} {sampled}"
        );
    }
}
