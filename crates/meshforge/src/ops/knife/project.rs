//! Lines seen along a direction: the view plane, a cutter's outline and the
//! pieces it cuts in every face.

use super::super::fill_loops::plane_basis;
use super::super::util::collect;
use super::arrange::split_segments;
use super::cells::Cut;
use super::fan::{pos64, vcross, vlen, vlerp, vsub, At, Bit, Fan, Run, N};
use super::index::Cells;
use super::poly::{cross2, dot2, len2, lerp2, nearest_on_seg, sub2, P2};
use super::{rounding, KnifeError, SharedWork, Work, MAX_KNIFE_POINTS};
use crate::handles::FaceId;
use crate::hash::FxHashMap;
use crate::math::{dot, length, normalize, Point3, Vec3};
use crate::mesh::{Mesh, DEAD, NONE};
use crate::weights::bvh::Bvh;

/// The plane seen along `w`.
pub(super) struct View {
    u: [f64; 3],
    v: [f64; 3],
    w: Vec3,
}

impl View {
    pub(super) fn new(direction: Vec3) -> View {
        let w = normalize(direction);
        let (u, v) = plane_basis(w);
        View {
            u: u.map(|x| x as f64),
            v: v.map(|x| x as f64),
            w,
        }
    }
    fn p64(&self, x: [f64; 3]) -> P2 {
        let d = |a: &[f64; 3]| a[0] * x[0] + a[1] * x[1] + a[2] * x[2];
        [d(&self.u), d(&self.v)]
    }
    fn p(&self, x: Point3) -> P2 {
        self.p64(x.map(|x| x as f64))
    }
    /// Turned towards the viewer.
    fn front(&self, newell: Vec3) -> bool {
        dot(newell, self.w) < -1e-6 * length(newell)
    }
}

/// Which surface points something else hides from the viewer.
pub(super) struct Hidden {
    bvh: Bvh,
    back: Vec3,
    near: f32,
}

impl Hidden {
    pub(super) fn new(mesh: &Mesh, view: &View) -> Hidden {
        let tris: Vec<[u32; 3]> = mesh
            .triangulate()
            .iter()
            .map(|t| t.map(|h| mesh.he[h.index()].from))
            .collect();
        let near = mesh.bounding_box().map_or(1e-4, |b| {
            let d: Vec3 = std::array::from_fn(|k| b.max[k] - b.min[k]);
            (length(d) * 1e-4).max(8.0 * rounding(&b) as f32)
        });
        Hidden {
            bvh: Bvh::new(mesh.positions(), &tris),
            back: view.w.map(|x| -x),
            near,
        }
    }
    fn hides(&self, p: [f64; 3]) -> bool {
        let p = p.map(|x| x as f32);
        self.bvh
            .intersect_any(p, self.back, self.near, f32::INFINITY)
    }
}

/// Straight segments in the view plane, found by box through a grid.
pub(super) struct Outline {
    pts: Vec<P2>,
    segs: Vec<(u32, u32)>,
    pub(super) closed: bool,
    cells: Cells,
    /// Per cell: the range of `ids` with its segments.
    start: Vec<u32>,
    ids: Vec<u32>,
}

impl Outline {
    /// The polyline `points`.
    pub(super) fn from_points(view: &View, points: &[Point3], closed: bool, thr: f64) -> Outline {
        let pts: Vec<P2> = points.iter().map(|&p| view.p(p)).collect();
        let n = pts.len() as u32;
        let mut segs: Vec<(u32, u32)> = (1..n).map(|i| (i - 1, i)).collect();
        if closed {
            segs.push((n - 1, 0));
        }
        let same = weld(&pts, thr);
        for s in &mut segs {
            *s = (same[s.0 as usize], same[s.1 as usize]);
        }
        segs.retain(|s| s.0 != s.1);
        Outline::new(pts, segs, closed, thr)
    }

    /// The outline of `cutter`: its open border, or its silhouette if it is
    /// closed, without the parts inside another part's outline.
    pub(super) fn from_mesh(view: &View, cutter: &Mesh, thr: f64) -> Result<Outline, KnifeError> {
        let mut segs: Vec<(u32, u32)> = Vec::new();
        for h in 0..cutter.he.len() {
            let x = cutter.he[h];
            if x.from != DEAD && x.face != NONE && cutter.he[h ^ 1].face == NONE {
                segs.push((x.from, cutter.he[h ^ 1].from));
            }
        }
        if segs.is_empty() {
            let front: Vec<bool> = collect(cutter.f_he.len(), |f| {
                cutter.f_he[f] != DEAD && view.front(cutter.face_newell(FaceId(f as u32)))
            });
            for h in 0..cutter.he.len() {
                let x = cutter.he[h];
                if x.from != DEAD
                    && x.face != NONE
                    && front[x.face as usize]
                    && !front[cutter.he[h ^ 1].face as usize]
                {
                    segs.push((x.from, cutter.he[h ^ 1].from));
                }
            }
        }
        if segs.len() > MAX_KNIFE_POINTS {
            return Err(KnifeError::PointCount(segs.len()));
        }
        // Keep only the used points.
        let mut slot = vec![NONE; cutter.v_he.len()];
        let mut pts: Vec<P2> = Vec::new();
        for s in &mut segs {
            for v in [&mut s.0, &mut s.1] {
                let k = &mut slot[*v as usize];
                if *k == NONE {
                    *k = pts.len() as u32;
                    pts.push(view.p(cutter.pos[*v as usize]));
                }
                *v = *k;
            }
        }
        // Seen edge-on, a flat cutter covers nothing.
        let at = |s: &(u32, u32)| (pts[s.0 as usize], pts[s.1 as usize]);
        let (cover, len) = segs.iter().map(at).fold((0.0, 0.0), |(c, l), (a, b)| {
            let o = pts[segs[0].0 as usize];
            (c + cross2(sub2(a, o), sub2(b, o)), l + len2(sub2(b, a)))
        });
        if segs.is_empty() || cover.abs() <= 1e-9 * len * len {
            return Err(KnifeError::NoOutline);
        }
        // (Leaving short edges out instead would open the outline.)
        let to = weld(&pts, thr);
        for s in &mut segs {
            *s = (to[s.0 as usize], to[s.1 as usize]);
        }
        segs.retain(|s| s.0 != s.1);
        if segs.is_empty() {
            return Err(KnifeError::TooSmall);
        }
        // Split the outlines where they cross; a part with the cutter on
        // both sides is not outline.
        let whole = Outline::new(pts.clone(), segs.clone(), true, thr);
        let (mut parts, _) = split_segments(&mut pts, &segs, thr, &mut Work::new())?;
        if (parts.len() as u64).saturating_mul(whole.row_len()) > super::MAX_STEPS {
            return Err(KnifeError::TooComplex);
        }
        let keep: Vec<bool> = collect(parts.len(), |i| {
            let (a, b) = (pts[parts[i].0 as usize], pts[parts[i].1 as usize]);
            let d = sub2(b, a);
            let l = len2(d);
            if l <= thr {
                return false;
            }
            let m = lerp2(a, b, 0.5);
            let o = [-d[1] / l * thr.max(1e-9 * l), d[0] / l * thr.max(1e-9 * l)];
            (whole.winding([m[0] + o[0], m[1] + o[1]]) == 0)
                != (whole.winding([m[0] - o[0], m[1] - o[1]]) == 0)
        });
        let mut k = keep.iter();
        parts.retain(|_| *k.next().expect("one flag per part"));
        if parts.is_empty() {
            return Err(KnifeError::TooSmall);
        }
        // What is left separates inside from outside everywhere, so even-odd
        // tests work on it.
        Ok(Outline::new(pts, parts, true, thr))
    }

    fn new(pts: Vec<P2>, segs: Vec<(u32, u32)>, closed: bool, pad: f64) -> Outline {
        let at = |k: usize| {
            let s: (u32, u32) = segs[k];
            (pts[s.0 as usize], pts[s.1 as usize])
        };
        let (cells, mut start) = Cells::fit(segs.len(), at, pad);
        let g = cells.g;
        for c in 0..g * g {
            start[c + 1] += start[c];
        }
        let mut next = start.clone();
        let mut ids = vec![0u32; start[g * g] as usize];
        for k in 0..segs.len() {
            let (a, b) = at(k);
            cells.walk(a, b, pad, |c| {
                ids[next[c] as usize] = k as u32;
                next[c] += 1;
            });
        }
        Outline {
            pts,
            segs,
            closed,
            cells,
            start,
            ids,
        }
    }

    /// The outline of a polygon.
    pub(super) fn of_polygon(poly: &[P2]) -> Outline {
        let n = poly.len() as u32;
        let segs = (0..n).map(|i| (i, (i + 1) % n)).collect();
        Outline::new(poly.to_vec(), segs, true, 0.0)
    }

    /// Entries in one row of the grid on average: what an inside test costs.
    pub(super) fn row_len(&self) -> u64 {
        (self.ids.len() / self.cells.g + 1) as u64
    }

    /// Entries in the grid.
    #[cfg(test)]
    pub(super) fn index_len(&self) -> usize {
        self.ids.len()
    }

    fn seg(&self, k: usize) -> (P2, P2) {
        let s = self.segs[k];
        (self.pts[s.0 as usize], self.pts[s.1 as usize])
    }

    /// Cells the box touches: `[x0, y0, x1, y1]`.
    fn reach(&self, lo: P2, hi: P2) -> Option<[usize; 4]> {
        if !(lo[0] <= self.cells.hi[0]
            && lo[1] <= self.cells.hi[1]
            && hi[0] >= self.cells.lo[0]
            && hi[1] >= self.cells.lo[1])
        {
            return None;
        }
        let c = |x: f64, k: usize| self.cells.slot(x, k);
        Some([c(lo[0], 0), c(lo[1], 1), c(hi[0], 0), c(hi[1], 1)])
    }

    /// Segments that may touch the box, ascending, into `out`; returns how
    /// many entries were looked at.
    fn near(&self, lo: P2, hi: P2, out: &mut Vec<u32>) -> usize {
        out.clear();
        let Some([x0, y0, x1, y1]) = self.reach(lo, hi) else {
            return 0;
        };
        for y in y0..=y1 {
            for x in x0..=x1 {
                let c = y * self.cells.g + x;
                out.extend_from_slice(
                    &self.ids[self.start[c] as usize..self.start[c + 1] as usize],
                );
            }
        }
        let all = out.len();
        if x1 > x0 || y1 > y0 {
            out.sort_unstable();
            out.dedup();
        }
        all
    }

    /// How often the outline goes round `q` (the segments' directions
    /// decide the sign).
    fn winding(&self, q: P2) -> i32 {
        self.rays(q, |_, up| if up { 1 } else { -1 })
    }

    /// Even-odd inside test.
    pub(super) fn inside(&self, q: P2) -> bool {
        self.rays(q, |_, _| 1) % 2 == 1
    }

    /// Sums `f` over the segments a ray from `q` to +x crosses.
    fn rays(&self, q: P2, f: impl Fn(u32, bool) -> i32) -> i32 {
        let Some([x0, y0, _, _]) = self.reach(q, q) else {
            return 0;
        };
        let mut n = 0;
        for x in x0..self.cells.g {
            let c = y0 * self.cells.g + x;
            for &k in &self.ids[self.start[c] as usize..self.start[c + 1] as usize] {
                let (a, b) = self.seg(k as usize);
                if (a[1] > q[1]) == (b[1] > q[1]) {
                    continue;
                }
                let at = a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
                // A segment lies in several cells: count it where it
                // crosses the ray's height.
                if at > q[0] && self.cells.slot(at, 0) == x {
                    n += f(k, b[1] > a[1]);
                }
            }
        }
        n
    }
}

/// For every point itself or, within the threshold, the nearest earlier point
/// that stayed itself.
fn weld(pts: &[P2], thr: f64) -> Vec<u32> {
    let far = (pts.iter().flatten()).fold(0.0f64, |m, x| m.max(x.abs()));
    let size = thr.max(1e-12 * far).max(1e-300);
    // (Points that stayed are apart, so few share a cell.)
    let mut last: FxHashMap<[i64; 2], u32> = FxHashMap::default();
    let mut before = vec![NONE; pts.len()];
    let mut to = Vec::with_capacity(pts.len());
    for (i, &p) in (0..).zip(pts) {
        let c = p.map(|x| (x / size).floor() as i64);
        let mut best = (f64::INFINITY, i);
        for k in 0..9 {
            let mut at = last.get(&[c[0] + k % 3 - 1, c[1] + k / 3 - 1]).copied();
            while let Some(q) = at.filter(|&q| q != NONE) {
                let d = len2(sub2(p, pts[q as usize]));
                if d <= thr && (d, q) < best {
                    best = (d, q);
                }
                at = Some(before[q as usize]);
            }
        }
        if best.1 == i {
            before[i as usize] = last.insert(c, i).unwrap_or(NONE);
        }
        to.push(best.1);
    }
    to
}

/// The bits the outline cuts in every face.
pub(super) fn cuts(
    mesh: &Mesh,
    view: &View,
    line: &Outline,
    hidden: Option<&Hidden>,
    thr: f64,
) -> Result<Vec<Cut>, KnifeError> {
    let work = SharedWork::default();
    let per_face: Vec<Option<Cut>> = collect(mesh.f_he.len(), |f| {
        // (Over the limit nothing is kept.)
        (mesh.f_he[f] != DEAD)
            .then(|| face_bits(mesh, view, line, hidden, thr, f as u32, &work))
            .flatten()
    });
    work.check()?;
    Ok(per_face.into_iter().flatten().collect())
}

/// The box of a face in the view, or `None` if it misses `line`.
fn seen(mesh: &Mesh, view: &View, line: &Outline, f: u32, pad: f64) -> Option<[P2; 2]> {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for v in mesh.face_vertices(FaceId(f)) {
        let p = view.p(mesh.pos[v.index()]);
        for k in 0..2 {
            lo[k] = lo[k].min(p[k] - pad);
            hi[k] = hi[k].max(p[k] + pad);
        }
    }
    line.reach(lo, hi).map(|_| [lo, hi])
}

/// Where a segment of the line meets a corner or wire, and whether that is
/// before its start (-1), after its end (1) or on it.
#[derive(Clone, Copy)]
struct Hit {
    at: At,
    r: f64,
    out: i8,
}

/// The bits in one face; `None` without any, or once `work` is used up.
///
/// Per segment every corner of the face is on the left, on the right or, up
/// to the threshold, on it. That alone says how the segment runs through each
/// triangle, so what one triangle says of a side the next one says too: the
/// line has no gaps, however the triangles lie to the view. A wire is met at
/// a place worked out from its two ends in its own order, the same for all
/// who share it; one between two corners on the segment is met along it.
fn face_bits(
    mesh: &Mesh,
    view: &View,
    line: &Outline,
    hidden: Option<&Hidden>,
    thr: f64,
    f: u32,
    work: &SharedWork,
) -> Option<Cut> {
    let [lo, hi] = seen(mesh, view, line, f, thr)?;
    work.add(0, 0).then_some(())?;
    let mut near = Vec::new();
    // (Gathering and sorting them costs a few steps each.)
    let looked = line.near(lo, hi, &mut near);
    work.add(8 * looked as u64, 0).then_some(())?;
    if near.is_empty() || hidden.is_some() && !view.front(mesh.face_newell(FaceId(f))) {
        return None;
    }
    let fan = Fan::new(mesh, f);
    let flat: Vec<P2> = fan
        .vs
        .iter()
        .map(|&v| view.p(mesh.pos[v as usize]))
        .collect();
    let mut bits: Vec<Bit> = Vec::new();
    // Per bit how far along the segment it starts and ends.
    let mut own: Vec<([f64; 2], Bit)> = Vec::new();
    let mut corners: Vec<(f64, Hit)> = Vec::with_capacity(flat.len());
    for &k in &near {
        let (q0, q1) = line.seg(k as usize);
        let (id0, id1) = line.segs[k as usize];
        let d = sub2(q1, q0);
        let len = len2(d);
        let d = d.map(|x| x / len);
        work.add(16 * flat.len() as u64, 0).then_some(())?;
        let out = |r: f64| match r {
            r if r < -1e-6 * thr => -1,
            r if r > len + 1e-6 * thr => 1,
            _ => 0,
        };
        corners.clear();
        corners.extend(flat.iter().zip(0..).map(|(&p, c)| {
            let to = sub2(p, q0);
            let (s, r) = (cross2(d, to), dot2(d, to));
            let end = len2(to) <= thr || len2(sub2(p, q1)) <= thr;
            let hit = Hit {
                at: At::Corner(c),
                r,
                out: if end { 0 } else { out(r) },
            };
            (if end || s.abs() <= thr { 0.0 } else { s }, hit)
        }));
        if corners.iter().all(|c| c.0 > 0.0) || corners.iter().all(|c| c.0 < 0.0) {
            continue;
        }
        own.clear();
        for (t, tri) in fan.tris.iter().enumerate() {
            let c = tri.map(|c| corners[c as usize]);
            let mut hits = [None; 3];
            for i in 0..3 {
                let (a, b) = (c[i], c[(i + 1) % 3]);
                hits[i] = if a.0 == 0.0 {
                    Some(a.1)
                } else if a.0 * b.0 < 0.0 {
                    let w = fan.sides[t][i];
                    let [a, b] = fan.wires[w as usize].map(|c| corners[c as usize]);
                    let x = a.0 / (a.0 - b.0);
                    let r = a.1.r + x * (b.1.r - a.1.r);
                    let t = (x * N as f64).round() as i64;
                    let at = At::Wire {
                        w,
                        t: t.clamp(1, N - 1),
                    };
                    Some(Hit { at, r, out: out(r) })
                } else {
                    None
                };
            }
            if hits.iter().all(|h| h.is_none()) {
                continue;
            }
            // The names each end of the segment has here belong together.
            // (A triangle seen edge-on may be all that joins them.)
            let tri = t as u32;
            let names = [(q0, id0), (q1, id1)].map(|(q, id)| within(&fan, t, &flat, q, id, thr));
            for (names, r) in names.iter().zip([0.0, len]) {
                let mut names = names.iter().flatten();
                let a = *names.next().expect("it has a place");
                for &b in names.filter(|&&b| b != a) {
                    let run = Run::Link;
                    own.push(([r; 2], Bit { tri, a, b, run }));
                }
            }
            let mut two = hits.into_iter().flatten();
            let (Some(a), Some(b), None) = (two.next(), two.next(), two.next()) else {
                continue;
            };
            if a.out == b.out && a.out != 0 {
                continue;
            }
            // From where it is met, or from the end of the segment within: of
            // its names there one beside where the segment is met, if any.
            let end = |h: Hit, other: Hit| {
                let (names, r) = match h.out {
                    0 => return (h.at, h.r),
                    -1 => (names[0], 0.0),
                    _ => (names[1], len),
                };
                let mut all = names.into_iter().flatten();
                let beside = |x: &At| other.out == 0 && fan.same_side(t, *x, other.at);
                let at = all.clone().find(beside).or(all.next());
                (at.expect("it has a place"), r)
            };
            // Corners on the segment count as just right of it, so it runs
            // along a side between two of them only in a triangle on its left.
            let run = match c.iter().filter(|c| c.0 == 0.0).count() {
                2 if c.iter().any(|c| c.0 < 0.0) => Run::Even,
                _ => Run::Odd,
            };
            let ((a, ra), (b, rb)) = (end(a, b), end(b, a));
            if a != b {
                let ([a, b], r) = match ra <= rb {
                    true => ([a, b], [ra, rb]),
                    false => ([b, a], [rb, ra]),
                };
                own.push((r, Bit { tri, a, b, run }));
            }
        }
        if let Some(h) = hidden {
            visible(mesh, &fan, h, &mut own);
        }
        work.add(0, own.len() as u64).then_some(())?;
        bits.extend(own.iter().map(|x| x.1));
    }
    (!bits.is_empty()).then_some(Cut { fan, bits })
}

/// Where the point `q` of the line is in triangle `t`: at a corner, or on a
/// side, within the threshold, or inside. The same for every segment that
/// ends there. All the sides as near are named, the nearest first: another
/// triangle there may have taken any of them.
fn within(fan: &Fan, t: usize, flat: &[P2], q: P2, key: u32, thr: f64) -> [Option<At>; 4] {
    let c = fan.tris[t];
    let p = c.map(|c| flat[c as usize]);
    let mut near = [(f64::INFINITY, None); 4];
    for i in 0..3 {
        let d = len2(sub2(q, p[i]));
        if d <= thr * (1.0 - 1e-6) && (near[0].1.is_none() || -d > near[0].0) {
            // (Before any side.)
            near[0] = (-d, Some(At::Corner(c[i])));
        }
        let w = fan.sides[t][i];
        let [a, b] = fan.wires[w as usize].map(|c| flat[c as usize]);
        let (r, d) = nearest_on_seg(a, b, q);
        if d <= thr * (1.0 + 1e-6) {
            near[i + 1] = (d, Some(fan.on(w, (r * N as f64).round() as i64)));
        }
    }
    near[0].0 = if near[0].1.is_some() {
        -1.0
    } else {
        f64::INFINITY
    };
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    if near[0].1.is_some() {
        return near.map(|x| x.1);
    }
    let (u, v, x) = (sub2(p[1], p[0]), sub2(p[2], p[0]), sub2(q, p[0]));
    let all = cross2(u, v);
    let part = |x: f64| ((x / all * N as f64).round() as i64).clamp(1, N - 2);
    let x1 = part(cross2(x, v));
    let y = part(cross2(u, x)).min(N - 1 - x1);
    [Some(At::In { key, x: x1, y }), None, None, None]
}

/// Keeps what the viewer sees of the bits of one segment. A run of bits
/// through the face is judged by its middle, whole.
fn visible(mesh: &Mesh, fan: &Fan, hidden: &Hidden, own: &mut Vec<([f64; 2], Bit)>) {
    own.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]).then(a.0[1].total_cmp(&b.0[1])));
    let mut keep = Vec::with_capacity(own.len());
    for run in own.chunk_by(|a, b| a.1.b == b.1.a || b.0[0] < a.0[1] || b.0[0] == b.0[1]) {
        let (a, b) = (run[0].0[0], run.iter().fold(0.0f64, |m, x| m.max(x.0[1])));
        let m = 0.5 * (a + b);
        let (r, x) = (run.iter())
            .find(|x| x.0[1] >= m && x.0[1] > x.0[0])
            .unwrap_or(&run[0]);
        let t = ((m - r[0]) / (r[1] - r[0]).max(1e-300)).clamp(0.0, 1.0);
        let [p, q] = [x.a, x.b].map(|e| fan.point(mesh, x.tri as usize, e));
        if !hidden.hides(vlerp(p, q, t)) {
            keep.extend_from_slice(run);
        }
    }
    *own = keep;
}

/// Faces inside the closed outline, ascending.
pub(super) fn inside_faces(
    mesh: &Mesh,
    view: &View,
    line: &Outline,
    hidden: Option<&Hidden>,
) -> Vec<FaceId> {
    let is_in: Vec<bool> = collect(mesh.f_he.len(), |f| {
        if mesh.f_he[f] == DEAD || seen(mesh, view, line, f as u32, 0.0).is_none() {
            return false;
        }
        let id = FaceId(f as u32);
        let newell = mesh.face_newell(id);
        if hidden.is_some() && !view.front(newell) {
            return false;
        }
        // The middle of its largest triangle in the view speaks for it.
        let mut tris = Vec::new();
        mesh.triangulate_face_into(id, &mut tris, &mut Vec::new());
        let mut best = (-1.0, [0.0; 3]);
        for t in tris {
            let p = t.map(|h| pos64(mesh, mesh.he[h.index()].from));
            let [a, b, c] = p.map(|p| view.p64(p));
            let all = vlen(vcross(vsub(p[1], p[0]), vsub(p[2], p[0])));
            // (Edge-on the largest at all.)
            let size = cross2(sub2(b, a), sub2(c, a)).abs() + 1e-6 * all;
            if size > best.0 {
                let mid = std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
                best = (size, mid);
            }
        }
        line.inside(view.p64(best.1)) && hidden.is_none_or(|h| !h.hides(best.1))
    });
    (0..is_in.len())
        .filter(|&f| is_in[f])
        .map(|f| FaceId(f as u32))
        .collect()
}
