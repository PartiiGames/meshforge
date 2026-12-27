//! quad-proto: a measured prototype of field-aligned quad remeshing. Not
//! part of the library's API; the design is docs/quad-remesh-design.md.
//!
//! ```sh
//! quad-proto IN.(obj|mfbq) FACES OUT.mfbq [--sharp DEG]
//! ```
//!
//! The fields follow Jakob, Tarini, Panozzo, Sorkine-Hornung, "Instant
//! Field-Aligned Meshes" (SIGGRAPH Asia 2015), written from the paper. The
//! mesh is then contracted in place by edge collapses that keep it a
//! manifold, instead of being rebuilt from the position field's graph.

use meshforge::ops::decimate::quality::{compare, QualityOptions};
use meshforge::Mesh;
use meshforge_bench::face_quality::FaceQuality;
use meshforge_bench::meshfile::{MeshFile, Topology};
use std::collections::BTreeMap;
use std::time::Instant;

type V3 = [f64; 3];

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn len(a: V3) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: V3) -> V3 {
    let l = len(a);
    if l > 0.0 {
        mul(a, 1.0 / l)
    } else {
        a
    }
}
/// `a` without its part along unit `n`.
fn flat(a: V3, n: V3) -> V3 {
    sub(a, mul(n, dot(a, n)))
}
fn any_tangent(n: V3) -> V3 {
    let k = if n[0].abs() < 0.6 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    unit(flat(k, n))
}

/// A triangle mesh that can split and collapse edges.
struct Tri {
    p: Vec<V3>,
    t: Vec<[u32; 3]>,
    /// Triangles at each vertex.
    at: Vec<Vec<u32>>,
}

const DEAD: [u32; 3] = [u32::MAX; 3];

impl Tri {
    fn new(p: Vec<V3>, t: Vec<[u32; 3]>) -> Tri {
        let mut at = vec![Vec::new(); p.len()];
        for (i, t) in t.iter().enumerate() {
            for &v in t {
                at[v as usize].push(i as u32);
            }
        }
        Tri { p, t, at }
    }

    /// Neighbours of `v`, sorted.
    fn ring(&self, v: u32) -> Vec<u32> {
        let mut r: Vec<u32> = self.at[v as usize]
            .iter()
            .flat_map(|&t| self.t[t as usize])
            .filter(|&w| w != v)
            .collect();
        r.sort_unstable();
        r.dedup();
        r
    }

    fn normal(&self, t: [u32; 3]) -> V3 {
        let [a, b, c] = t.map(|v| self.p[v as usize]);
        cross(sub(b, a), sub(c, a))
    }

    fn shared(&self, a: u32, b: u32) -> Vec<u32> {
        self.at[a as usize]
            .iter()
            .copied()
            .filter(|&t| self.t[t as usize].contains(&b))
            .collect()
    }

    /// Cuts every edge longer than `max` at its middle until none is left.
    fn refine(&mut self, max: f64) {
        loop {
            let mut long: Vec<(f64, u32, u32)> = Vec::new();
            for t in &self.t {
                for k in 0..3 {
                    let (a, b) = (t[k], t[(k + 1) % 3]);
                    let l = len(sub(self.p[a as usize], self.p[b as usize]));
                    if a < b && l > max {
                        long.push((l, a, b));
                    }
                }
            }
            if long.is_empty() {
                return;
            }
            long.sort_by(|x, y| y.0.total_cmp(&x.0).then((x.1, x.2).cmp(&(y.1, y.2))));
            let mut touched = vec![false; self.t.len()];
            for (_, a, b) in long {
                let ts = self.shared(a, b);
                if ts.iter().any(|&t| touched.get(t as usize).copied().unwrap_or(true)) {
                    continue;
                }
                let m = self.p.len() as u32;
                self.p.push(mul(add(self.p[a as usize], self.p[b as usize]), 0.5));
                self.at.push(Vec::new());
                for t in ts {
                    touched[t as usize] = true;
                    let old = self.t[t as usize];
                    let new = self.t.len() as u32;
                    self.t[t as usize] = old.map(|v| if v == b { m } else { v });
                    self.t.push(old.map(|v| if v == a { m } else { v }));
                    self.at[b as usize].retain(|&x| x != t);
                    self.at[b as usize].push(new);
                    self.at[m as usize].extend([t, new]);
                    let c = old.into_iter().find(|&v| v != a && v != b).unwrap();
                    self.at[c as usize].push(new);
                }
            }
        }
    }

    /// Collapses `b` into `a` at `to` if the surface stays a manifold and
    /// no triangle turns over (`turn`: least cosine kept).
    fn collapse(&mut self, a: u32, b: u32, to: V3, turn: f64) -> bool {
        let gone = self.shared(a, b);
        if gone.len() != 2 {
            return false;
        }
        let (ra, rb) = (self.ring(a), self.ring(b));
        let common = ra.iter().filter(|v| rb.binary_search(v).is_ok()).count();
        if common != 2 || ra.len() + rb.len() < 4 + 3 + 1 {
            return false;
        }
        // The two far corners must keep three neighbours or more.
        for &t in &gone {
            let c = self.t[t as usize].into_iter().find(|&v| v != a && v != b).unwrap();
            if self.at[c as usize].len() <= 3 {
                return false;
            }
        }
        for v in [a, b] {
            for &t in &self.at[v as usize] {
                if gone.contains(&t) {
                    continue;
                }
                let old = self.normal(self.t[t as usize]);
                let q = self.t[t as usize].map(|w| if w == a || w == b { to } else { self.p[w as usize] });
                let new = cross(sub(q[1], q[0]), sub(q[2], q[0]));
                if dot(old, new) < turn * len(old) * len(new) || len(new) <= 1e-9 * len(sub(q[1], q[0])).powi(2) {
                    return false;
                }
            }
        }
        for t in gone {
            for v in self.t[t as usize] {
                self.at[v as usize].retain(|&x| x != t);
            }
            self.t[t as usize] = DEAD;
        }
        for t in std::mem::take(&mut self.at[b as usize]) {
            for v in &mut self.t[t as usize] {
                if *v == b {
                    *v = a;
                }
            }
            self.at[a as usize].push(t);
        }
        self.p[a as usize] = to;
        true
    }

    fn edges(&self) -> Vec<(u32, u32)> {
        let mut e: Vec<(u32, u32)> = self
            .t
            .iter()
            .filter(|t| **t != DEAD)
            .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
            .map(|(a, b)| (a.min(b), a.max(b)))
            .collect();
        e.sort_unstable();
        e.dedup();
        e
    }
}

/// One level of the multiresolution graph.
struct Level {
    p: Vec<V3>,
    n: Vec<V3>,
    area: Vec<f64>,
    /// Neighbours and weights.
    adj: Vec<Vec<(u32, f64)>>,
    /// The coarser vertex each vertex belongs to.
    up: Vec<u32>,
    /// A direction and point the field must keep (sharp edges).
    fixed: Vec<Option<V3>>,
}

impl Level {
    /// Pairs neighbours with alike normals and areas.
    fn coarser(&mut self) -> Level {
        let n = self.p.len();
        let mut e: Vec<(f64, u32, u32)> = Vec::new();
        for i in 0..n {
            for &(j, _) in &self.adj[i] {
                let j = j as usize;
                if i < j {
                    let r = (self.area[i] / self.area[j]).min(self.area[j] / self.area[i]);
                    e.push((dot(self.n[i], self.n[j]) * r, i as u32, j as u32));
                }
            }
        }
        e.sort_by(|x, y| y.0.total_cmp(&x.0).then((x.1, x.2).cmp(&(y.1, y.2))));
        self.up = vec![u32::MAX; n];
        let mut c = Level { p: vec![], n: vec![], area: vec![], adj: vec![], up: vec![], fixed: vec![] };
        let mut push = |s: &mut Level, m: &[usize]| {
            let k = c.p.len() as u32;
            let a: f64 = m.iter().map(|&i| s.area[i]).sum();
            let sum = |v: &[V3]| m.iter().fold([0.0; 3], |x, &i| add(x, mul(v[i], s.area[i] / a)));
            c.p.push(sum(&s.p));
            c.n.push(unit(sum(&s.n)));
            c.area.push(a);
            c.fixed.push(m.iter().find_map(|&i| s.fixed[i]));
            for &i in m {
                s.up[i] = k;
            }
        };
        for (_, i, j) in e {
            if self.up[i as usize] == u32::MAX && self.up[j as usize] == u32::MAX {
                push(self, &[i as usize, j as usize]);
            }
        }
        for i in 0..n {
            if self.up[i] == u32::MAX {
                push(self, &[i]);
            }
        }
        let mut adj: Vec<BTreeMap<u32, f64>> = vec![BTreeMap::new(); c.p.len()];
        for i in 0..n {
            for &(j, w) in &self.adj[i] {
                let (a, b) = (self.up[i], self.up[j as usize]);
                if a != b {
                    *adj[a as usize].entry(b).or_insert(0.0) += w;
                }
            }
        }
        c.adj = adj.into_iter().map(|m| m.into_iter().collect()).collect();
        c
    }
}

/// The two cross-field directions of `a` and `b` that agree best.
fn agree(a: V3, na: V3, b: V3, nb: V3) -> (V3, V3) {
    let (pa, pb) = ([a, cross(na, a)], [b, cross(nb, b)]);
    let mut best = (-1.0, pa[0], pb[0]);
    for x in pa {
        for y in pb {
            let d = dot(x, y);
            if d.abs() > best.0 {
                best = (d.abs(), x, if d < 0.0 { mul(y, -1.0) } else { y });
            }
        }
    }
    (best.1, best.2)
}

fn smooth_directions(l: &Level, o: &mut [V3], rounds: usize) {
    for _ in 0..rounds {
        for i in 0..o.len() {
            if l.fixed[i].is_some() {
                continue;
            }
            let (mut s, mut w) = (o[i], 0.0);
            for &(j, wj) in &l.adj[i] {
                let (a, b) = agree(s, l.n[i], o[j as usize], l.n[j as usize]);
                let x = flat(add(mul(a, w), mul(b, wj)), l.n[i]);
                if len(x) > 1e-12 {
                    s = unit(x);
                    w += wj;
                }
            }
            o[i] = s;
        }
    }
}

/// A frame: normal, first direction, lattice origin.
#[derive(Clone, Copy)]
struct Frame {
    v: V3,
    n: V3,
    o: V3,
    p: V3,
}

/// The point near both tangent planes, between their vertices.
fn middle(a: &Frame, b: &Frame) -> V3 {
    let nn = dot(a.n, b.n);
    let (ab, ba) = (dot(a.n, b.v) - dot(a.n, a.v), dot(b.n, a.v) - dot(b.n, b.v));
    let k = 1.0 / (1.0 - nn * nn + 1e-4);
    let (la, lb) = (2.0 * (ab - nn * ba) * k, 2.0 * (ba - nn * ab) * k);
    sub(mul(add(a.v, b.v), 0.5), mul(add(mul(a.n, la), mul(b.n, lb)), 0.25))
}

/// The closest lattice points of two frames (directions already agreeing)
/// and their lattice coordinates.
fn nearest(a: &Frame, b: &Frame, s: f64) -> ([V3; 2], [[i64; 2]; 2]) {
    let m = middle(a, b);
    let corner = |f: &Frame| {
        let d = sub(m, f.p);
        let t = cross(f.n, f.o);
        [(dot(f.o, d) / s).floor(), (dot(t, d) / s).floor()]
    };
    let at = |f: &Frame, c: [f64; 2]| add(f.p, add(mul(f.o, c[0] * s), mul(cross(f.n, f.o), c[1] * s)));
    let (ca, cb) = (corner(a), corner(b));
    let mut best = (f64::INFINITY, [a.p, b.p], [[0; 2]; 2]);
    for i in 0..4 {
        for j in 0..4 {
            let x = [ca[0] + (i & 1) as f64, ca[1] + (i >> 1) as f64];
            let y = [cb[0] + (j & 1) as f64, cb[1] + (j >> 1) as f64];
            let (p, q) = (at(a, x), at(b, y));
            let d = dot(sub(p, q), sub(p, q));
            if d < best.0 {
                best = (d, [p, q], [x.map(|c| c as i64), y.map(|c| c as i64)]);
            }
        }
    }
    (best.1, best.2)
}

fn smooth_positions(l: &Level, o: &[V3], p: &mut [V3], s: f64, rounds: usize) {
    for _ in 0..rounds {
        for i in 0..p.len() {
            let (n, v) = (l.n[i], l.p[i]);
            let (mut x, mut w) = (p[i], 0.0);
            for &(j, wj) in &l.adj[i] {
                let j = j as usize;
                // Sharp-edge vertices listen to their own kind only.
                if l.fixed[i].is_some() && l.fixed[j].is_none() {
                    continue;
                }
                let (a, b) = agree(o[i], n, o[j], l.n[j]);
                let fa = Frame { v, n, o: a, p: x };
                let fb = Frame { v: l.p[j], n: l.n[j], o: b, p: p[j] };
                let ([pa, pb], _) = nearest(&fa, &fb, s);
                x = mul(add(mul(pa, w), mul(pb, wj)), 1.0 / (w + wj));
                w += wj;
                x = sub(x, mul(n, dot(n, sub(x, v))));
            }
            if let Some(d) = l.fixed[i] {
                // On the sharp edge's line.
                x = add(v, mul(d, dot(d, sub(x, v))));
            }
            // The lattice point closest to the vertex.
            let t = cross(n, o[i]);
            let d = sub(v, x);
            let r = |q: V3| (dot(q, d) / s).round() * s;
            p[i] = add(x, add(mul(o[i], r(o[i])), mul(t, r(t))));
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let faces: usize = args[2].parse().expect("faces");
    let sharp = args
        .iter()
        .position(|a| a == "--sharp")
        .map_or(180.0, |i| args[i + 1].parse::<f64>().expect("degrees"));
    let src: Mesh = if args[1].ends_with(".obj") {
        meshforge::io::obj::import_obj(&std::fs::read(&args[1]).expect("input")).expect("obj")
    } else {
        let f = MeshFile::read(std::path::Path::new(&args[1])).expect("input");
        f.to_mesh(&f.pos).expect("mesh")
    };
    let t0 = Instant::now();
    let mut m = src.clone();
    m.compact();
    let area: f64 = m.faces().map(|f| m.face_area(f) as f64).sum();
    let s = (area / faces as f64).sqrt();
    let mut tri = Tri::new(
        m.positions().iter().map(|p| p.map(f64::from)).collect(),
        m.triangulate().iter().map(|t| t.map(|c| m.from_vertex(c).index() as u32)).collect(),
    );
    tri.refine(0.5 * s);
    let t_refine = t0.elapsed();
    let nv = tri.p.len();
    // Normals, areas, sharp edges.
    let (mut n, mut ar) = (vec![[0.0; 3]; nv], vec![0.0; nv]);
    for t in &tri.t {
        let x = tri.normal(*t);
        for &v in t {
            n[v as usize] = add(n[v as usize], x);
            ar[v as usize] += len(x) / 6.0;
        }
    }
    let edges = tri.edges();
    let mut fixed = vec![None; nv];
    let mut ends = vec![0u32; nv];
    for &(a, b) in &edges {
        let ts = tri.shared(a, b);
        if ts.len() == 2 {
            let q = [0, 1].map(|k| unit(tri.normal(tri.t[ts[k] as usize])));
            if dot(q[0], q[1]) < sharp.to_radians().cos() {
                let d = unit(sub(tri.p[b as usize], tri.p[a as usize]));
                for v in [a, b] {
                    fixed[v as usize] = Some(d);
                    ends[v as usize] += 1;
                }
            }
        }
    }
    let mut adj = vec![Vec::new(); nv];
    for &(a, b) in &edges {
        adj[a as usize].push((b, 1.0));
        adj[b as usize].push((a, 1.0));
    }
    let n: Vec<V3> = n.into_iter().map(unit).collect();
    let fixed: Vec<Option<V3>> = fixed.into_iter().zip(&n).map(|(f, &n)| f.map(|d| unit(flat(d, n)))).collect();
    let mut levels = vec![Level { p: tri.p.clone(), n, area: ar, adj, up: vec![], fixed }];
    while levels.last().unwrap().p.len() > 16 {
        let k = levels.last_mut().unwrap();
        let before = k.p.len();
        let c = k.coarser();
        let after = c.p.len();
        levels.push(c);
        if after == before {
            break;
        }
    }
    // Directions, then positions, from coarse to fine.
    let top = levels.len() - 1;
    let mut o: Vec<V3> = levels[top].n.iter().map(|&n| any_tangent(n)).collect();
    for k in (0..=top).rev() {
        if k < top {
            let l = &levels[k];
            o = (0..l.p.len()).map(|i| unit(flat(o[l.up[i] as usize], l.n[i]))).collect();
        }
        for (o, f) in o.iter_mut().zip(&levels[k].fixed) {
            if let Some(d) = f {
                *o = *d;
            }
        }
        smooth_directions(&levels[k], &mut o, 6);
    }
    let l = &levels[0];
    let mut dirs = vec![o.clone()];
    for k in 1..=top {
        // Coarse directions again, from the fine ones.
        let c = &levels[k];
        let mut x = vec![[0.0; 3]; c.p.len()];
        for (i, &u) in levels[k - 1].up.iter().enumerate() {
            if x[u as usize] == [0.0; 3] {
                x[u as usize] = unit(flat(dirs[k - 1][i], c.n[u as usize]));
            }
        }
        dirs.push(x);
    }
    let mut p: Vec<V3> = levels[top].p.clone();
    for k in (0..=top).rev() {
        let l = &levels[k];
        if k < top {
            p = (0..l.p.len())
                .map(|i| {
                    let x = p[l.up[i] as usize];
                    sub(x, mul(l.n[i], dot(l.n[i], sub(x, l.p[i]))))
                })
                .collect();
        }
        smooth_positions(l, &dirs[k], &mut p, s, 6);
    }
    let t_fields = t0.elapsed();
    // Contract the edges whose ends share a lattice point, closest first.
    let step = |a: usize, b: usize| {
        let (x, y) = agree(o[a], l.n[a], o[b], l.n[b]);
        let fa = Frame { v: l.p[a], n: l.n[a], o: x, p: p[a] };
        let fb = Frame { v: l.p[b], n: l.n[b], o: y, p: p[b] };
        let (_, c) = nearest(&fa, &fb, s);
        ((c[0][0] - c[1][0]).abs(), (c[0][1] - c[1][1]).abs())
    };
    let mut same: Vec<(f64, u32, u32)> = edges
        .iter()
        .filter(|&&(a, b)| step(a as usize, b as usize) == (0, 0))
        .map(|&(a, b)| (len(sub(p[a as usize], p[b as usize])), a, b))
        .collect();
    same.sort_by(|x, y| x.0.total_cmp(&y.0).then((x.1, x.2).cmp(&(y.1, y.2))));
    let mut root: Vec<u32> = (0..nv as u32).collect();
    fn find(r: &mut [u32], mut a: u32) -> u32 {
        while r[a as usize] != a {
            r[a as usize] = r[r[a as usize] as usize];
            a = r[a as usize];
        }
        a
    }
    // Where each vertex wants to be, and how many it stands for.
    let mut goal = p.clone();
    let mut weight = vec![1.0f64; nv];
    let mut pass = |tri: &mut Tri, root: &mut [u32], list: &[(f64, u32, u32)], turn: f64| -> usize {
        let mut done = 0;
        for &(_, a, b) in list {
            let (a, b) = (find(root, a), find(root, b));
            if a == b {
                continue;
            }
            let (wa, wb) = (weight[a as usize], weight[b as usize]);
            let g = mul(add(mul(goal[a as usize], wa), mul(goal[b as usize], wb)), 1.0 / (wa + wb));
            let mid = mul(add(tri.p[a as usize], tri.p[b as usize]), 0.5);
            // At the lattice point if that turns nothing over, else between.
            let ok = [g, mid, tri.p[a as usize], tri.p[b as usize]]
                .into_iter()
                .any(|to| tri.collapse(a, b, to, turn));
            if ok {
                root[b as usize] = a;
                goal[a as usize] = g;
                weight[a as usize] = wa + wb;
                done += 1;
            }
        }
        done
    };
    for turn in [0.2, 0.2, 0.0, 0.0, -0.5, -0.5, -0.5] {
        pass(&mut tri, &mut root, &same, turn);
    }
    // Anything still much shorter than a quad's side.
    for turn in [0.2, 0.0, -0.5] {
        let mut short: Vec<(f64, u32, u32)> = tri
            .edges()
            .into_iter()
            .map(|(a, b)| (len(sub(tri.p[a as usize], tri.p[b as usize])), a, b))
            .filter(|e| e.0 < 0.5 * s)
            .collect();
        short.sort_by(|x, y| x.0.total_cmp(&y.0).then((x.1, x.2).cmp(&(y.1, y.2))));
        pass(&mut tri, &mut root, &short, turn);
    }
    for v in 0..nv {
        if !tri.at[v].is_empty() {
            tri.p[v] = goal[v];
        }
    }
    let t_contract = t0.elapsed();
    // Join triangle pairs across the edge that is a diagonal: best corner
    // angles first.
    let mut pairs: Vec<(f64, u32, u32, [u32; 4])> = Vec::new();
    for (a, b) in tri.edges() {
        let ts = tri.shared(a, b);
        if ts.len() != 2 {
            continue;
        }
        let far = |t: u32| tri.t[t as usize].into_iter().find(|&v| v != a && v != b).unwrap();
        // Triangle 0 runs a -> b.
        let t = tri.t[ts[0] as usize];
        let k = t.iter().position(|&v| v == a).unwrap();
        let (t0, t1) = if t[(k + 1) % 3] == b { (ts[0], ts[1]) } else { (ts[1], ts[0]) };
        let q = [a, far(t1), b, far(t0)];
        let e: f64 = (0..4)
            .map(|i| {
                let x = |k: usize| tri.p[q[k % 4] as usize];
                let (u, v) = (unit(sub(x(i + 1), x(i))), unit(sub(x(i + 3), x(i))));
                (dot(u, v).clamp(-1.0, 1.0).acos().to_degrees() - 90.0).abs()
            })
            .fold(0.0, f64::max);
        if e < 80.0 {
            pairs.push((e, t0, t1, q));
        }
    }
    pairs.sort_by(|x, y| x.0.total_cmp(&y.0).then((x.1, x.2).cmp(&(y.1, y.2))));
    let mut used = vec![false; tri.t.len()];
    let mut out: Vec<Vec<u32>> = Vec::new();
    for (_, a, b, q) in pairs {
        if !used[a as usize] && !used[b as usize] {
            used[a as usize] = true;
            used[b as usize] = true;
            out.push(q.to_vec());
        }
    }
    for (i, t) in tri.t.iter().enumerate() {
        if *t != DEAD && !used[i] {
            out.push(t.to_vec());
        }
    }
    // Relax in the tangent plane and return to the source surface.
    let mut ring = vec![Vec::new(); nv];
    for f in &out {
        for k in 0..f.len() {
            let (a, b) = (f[k], f[(k + 1) % f.len()]);
            ring[a as usize].push(b);
        }
    }
    let target = meshforge::ops::fit::FitTarget::new(&m).expect("source has faces");
    for round in 0..4 {
        let old = tri.p.clone();
        for v in 0..nv {
            if ring[v].is_empty() {
                continue;
            }
            let mut x = old[v];
            if round > 0 && l.fixed[v].is_none() {
                let c = ring[v].iter().fold([0.0; 3], |c, &w| add(c, old[w as usize]));
                x = add(mul(x, 0.5), mul(c, 0.5 / ring[v].len() as f64));
            }
            if let Some(h) = target.nearest(x.map(|c| c as f32)) {
                x = h.point.map(f64::from);
            }
            tri.p[v] = x;
        }
    }
    let mut id = vec![u32::MAX; nv];
    let mut pos: Vec<[f32; 3]> = Vec::new();
    for f in &mut out {
        for v in f {
            if id[*v as usize] == u32::MAX {
                id[*v as usize] = pos.len() as u32;
                pos.push(tri.p[*v as usize].map(|c| c as f32));
            }
            *v = id[*v as usize];
        }
    }
    let res = Mesh::from_polygons(&pos, &out).expect("result");
    let total = t0.elapsed();
    let f = MeshFile::from_mesh(&res, None, None);
    f.write(std::path::Path::new(&args[3])).expect("write");
    report("quad-proto", &src, &f);
    println!(
        "TIME total {:.1} ms: refine {:.1}, fields {:.1}, contract {:.1}; {} working vertices",
        total.as_secs_f64() * 1e3,
        t_refine.as_secs_f64() * 1e3,
        (t_fields - t_refine).as_secs_f64() * 1e3,
        (t_contract - t_fields).as_secs_f64() * 1e3,
        nv
    );
    // Another tool's result, measured the same way.
    if let Some(i) = args.iter().position(|a| a == "--against") {
        let m = meshforge::io::obj::import_obj(&std::fs::read(&args[i + 1]).expect("--against")).expect("obj");
        let f = MeshFile::from_mesh(&m, None, None);
        report("against", &src, &f);
    }
}

fn report(name: &str, src: &Mesh, f: &MeshFile) {
    let t = Topology::of(f);
    let q = FaceQuality::of(f);
    let c = compare(src, &f.to_mesh(&f.pos).expect("mesh"), &QualityOptions::default());
    println!(
        "QUADS {name}: {} faces, quads {:.1}%, valence 4 {:.1}%, H {:.3}% mean {:.4}%, normal mean {:.2} deg, corner error {:.1} deg (p5 {:.0} p95 {:.0}), aspect {:.2}, open {} nonmanifold {}",
        f.sizes.len(),
        q.quads * 100.0,
        q.valence4 * 100.0,
        c.hausdorff * 100.0,
        c.mean * 100.0,
        c.normal_dev_mean_deg,
        q.angle_error,
        q.angles[1],
        q.angles[2],
        q.aspect[0],
        t.boundary_edges,
        t.nonmanifold_edges
    );
}
