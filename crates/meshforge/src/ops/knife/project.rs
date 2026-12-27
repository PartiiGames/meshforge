//! Lines seen along a direction: the view plane, a cutter's outline and the
//! pieces it cuts in every face.

use super::super::fill_loops::plane_basis;
use super::super::poly2::{
    area2, cross2, interior_point, len2, lerp2, mean_value, nearest_on_seg, point_in_polygon,
    seg_cross, sub2, P2,
};
use super::super::util::collect;
use super::arrange::{edge_point, split_segments, Frame};
use super::{along_edge, rounding, End, KnifeError, Piece, SharedWork, Work, MAX_KNIFE_POINTS};
use crate::handles::FaceId;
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
    lo: P2,
    hi: P2,
    cell: f64,
    g: usize,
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
        // Points on top of the last one are the same point.
        let mut same: Vec<u32> = (0..n).collect();
        for i in 1..n as usize {
            if len2(sub2(pts[i], pts[same[i - 1] as usize])) <= thr {
                same[i] = same[i - 1];
            }
        }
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
        segs.retain(|s| len2(sub2(pts[s.0 as usize], pts[s.1 as usize])) > thr);
        if segs.is_empty() {
            return Err(KnifeError::NoOutline);
        }
        // Split the outlines where they cross; a part with the cutter on
        // both sides is not outline.
        let whole = Outline::new(pts.clone(), segs.clone(), true, thr);
        let mut parts = split_segments(&mut pts, &segs, thr, &mut Work::new())?;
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
            return Err(KnifeError::NoOutline);
        }
        // What is left separates inside from outside everywhere, so even-odd
        // tests work on it.
        Ok(Outline::new(pts, parts, true, thr))
    }

    fn new(pts: Vec<P2>, segs: Vec<(u32, u32)>, closed: bool, pad: f64) -> Outline {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for s in &segs {
            for p in [pts[s.0 as usize], pts[s.1 as usize]] {
                for k in 0..2 {
                    lo[k] = lo[k].min(p[k] - pad);
                    hi[k] = hi[k].max(p[k] + pad);
                }
            }
        }
        let ext = (hi[0] - lo[0]).max(hi[1] - lo[1]);
        let mut o = Outline {
            pts,
            segs,
            closed,
            lo,
            hi,
            cell: 1.0,
            g: 1,
            start: Vec::new(),
            ids: Vec::new(),
        };
        // As many cells as segments, or fewer when they are long: at most
        // about 64 entries per segment.
        let most = 64 * o.segs.len() as u64 + 4096;
        let mut g = ((o.segs.len() as f64).sqrt().ceil() as usize).clamp(1, 256);
        if !(ext > 0.0 && ext.is_finite()) {
            g = 1;
        }
        let start = loop {
            o.g = g;
            o.cell = if g > 1 { ext / g as f64 } else { 1.0 };
            let mut start = vec![0u32; g * g + 1];
            let mut n = 0u64;
            for k in 0..o.segs.len() {
                o.walk(k, pad, |c| {
                    start[c + 1] += 1;
                    n += 1;
                });
                if n > most && g > 1 {
                    break;
                }
            }
            if n <= most || g == 1 {
                break start;
            }
            g = g.div_ceil(2);
        };
        let mut start = start;
        for c in 0..g * g {
            start[c + 1] += start[c];
        }
        let mut at = start.clone();
        let mut ids = vec![0u32; start[g * g] as usize];
        for k in 0..o.segs.len() {
            o.walk(k, pad, |c| {
                ids[at[c] as usize] = k as u32;
                at[c] += 1;
            });
        }
        o.start = start;
        o.ids = ids;
        o
    }

    /// Calls `f` once with every cell segment `k` comes within `pad` of
    /// (and a few around them).
    fn walk(&self, k: usize, pad: f64, mut f: impl FnMut(usize)) {
        let (a, b) = self.seg(k);
        // Past any rounding of the coordinates and of the cell bounds.
        let size = (self.lo.iter().chain(&self.hi)).fold(0.0f64, |s, x| s.max(x.abs()));
        let pad = pad + 1e-6 * self.cell + 1e-12 * size;
        let row = |y: f64| self.slot(y, 1);
        let (lo, hi) = (a[1].min(b[1]), a[1].max(b[1]));
        let d = sub2(b, a);
        for y in row(lo - pad)..=row(hi + pad) {
            // The part of the segment in this row, by its x.
            let (mut x0, mut x1) = (a[0].min(b[0]), a[0].max(b[0]));
            if d[1] != 0.0 && hi > lo {
                let at = |h: f64| a[0] + ((h - a[1]) / d[1]).clamp(0.0, 1.0) * d[0];
                let bottom = self.lo[1] + y as f64 * self.cell - pad;
                let (p, q) = (at(bottom), at(bottom + self.cell + 2.0 * pad));
                // (The end rows reach on outwards.)
                if y > 0 && y + 1 < self.g {
                    (x0, x1) = (p.min(q), p.max(q));
                }
            }
            for x in self.slot(x0 - pad, 0)..=self.slot(x1 + pad, 0) {
                f(y * self.g + x);
            }
        }
    }

    /// The column (`k` 0) or row (1) of a coordinate, the outer ones
    /// reaching on outwards.
    fn slot(&self, x: f64, k: usize) -> usize {
        (((x - self.lo[k]) / self.cell).max(0.0) as usize).min(self.g - 1)
    }

    /// Entries in one row of the grid on average: what an inside test costs.
    pub(super) fn row_len(&self) -> u64 {
        (self.ids.len() / self.g + 1) as u64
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
    fn cells(&self, lo: P2, hi: P2) -> Option<[usize; 4]> {
        if !(lo[0] <= self.hi[0]
            && lo[1] <= self.hi[1]
            && hi[0] >= self.lo[0]
            && hi[1] >= self.lo[1])
        {
            return None;
        }
        let c = |x: f64, k: usize| self.slot(x, k);
        Some([c(lo[0], 0), c(lo[1], 1), c(hi[0], 0), c(hi[1], 1)])
    }

    /// Segments that may touch the box, ascending, into `out`.
    fn near(&self, lo: P2, hi: P2, out: &mut Vec<u32>) {
        out.clear();
        let Some([x0, y0, x1, y1]) = self.cells(lo, hi) else {
            return;
        };
        for y in y0..=y1 {
            for x in x0..=x1 {
                let c = y * self.g + x;
                out.extend_from_slice(
                    &self.ids[self.start[c] as usize..self.start[c + 1] as usize],
                );
            }
        }
        if x1 > x0 || y1 > y0 {
            out.sort_unstable();
            out.dedup();
        }
    }

    /// How often the outline goes round `q` (the segments' directions
    /// decide the sign).
    fn winding(&self, q: P2) -> i32 {
        self.rays(q, |_, up| if up { 1 } else { -1 })
    }

    /// Even-odd inside test.
    fn inside(&self, q: P2) -> bool {
        self.rays(q, |_, _| 1) % 2 == 1
    }

    /// Sums `f` over the segments a ray from `q` to +x crosses.
    fn rays(&self, q: P2, f: impl Fn(u32, bool) -> i32) -> i32 {
        let Some([x0, y0, _, _]) = self.cells(q, q) else {
            return 0;
        };
        let mut n = 0;
        for x in x0..self.g {
            let c = y0 * self.g + x;
            for &k in &self.ids[self.start[c] as usize..self.start[c + 1] as usize] {
                let (a, b) = self.seg(k as usize);
                if (a[1] > q[1]) == (b[1] > q[1]) {
                    continue;
                }
                let at = a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
                // A segment lies in several cells: count it where it
                // crosses the ray's height.
                if at > q[0] && self.slot(at, 0) == x {
                    n += f(k, b[1] > a[1]);
                }
            }
        }
        n
    }
}

/// Whether end point `k` (0 or 1) of the segment lies on edge `a-b` away
/// from the edge's vertices: its fraction there.
fn end_on_edge(a: P2, b: P2, q: P2, thr: f64) -> Option<f64> {
    let (t, d) = nearest_on_seg(a, b, q);
    (d <= thr && len2(sub2(q, a)) > thr && len2(sub2(q, b)) > thr).then_some(t)
}

/// The pieces the outline cuts in every face.
pub(super) fn pieces(
    mesh: &Mesh,
    view: &View,
    line: &Outline,
    hidden: Option<&Hidden>,
    thr: f64,
) -> Result<Vec<Piece>, KnifeError> {
    let work = SharedWork::default();
    let per_face: Vec<Vec<Piece>> = collect(mesh.f_he.len(), |f| {
        let mut out = Vec::new();
        // (Over the limit nothing is kept.)
        if mesh.f_he[f] != DEAD
            && face_pieces(mesh, view, line, hidden, thr, f as u32, &work, &mut out).is_none()
        {
            out = Vec::new();
        }
        out
    });
    work.check()?;
    Ok(per_face.into_iter().flatten().collect())
}

/// Vertices, 2D outline and its box, or `None` if the box misses `line`.
fn seen(mesh: &Mesh, view: &View, line: &Outline, f: u32, pad: f64) -> Option<[P2; 2]> {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for v in mesh.face_vertices(FaceId(f)) {
        let p = view.p(mesh.pos[v.index()]);
        for k in 0..2 {
            lo[k] = lo[k].min(p[k] - pad);
            hi[k] = hi[k].max(p[k] + pad);
        }
    }
    line.cells(lo, hi).map(|_| [lo, hi])
}

/// `None` once `work` is used up.
#[allow(clippy::too_many_arguments)]
fn face_pieces(
    mesh: &Mesh,
    view: &View,
    line: &Outline,
    hidden: Option<&Hidden>,
    thr: f64,
    f: u32,
    work: &SharedWork,
    out: &mut Vec<Piece>,
) -> Option<()> {
    let Some([lo, hi]) = seen(mesh, view, line, f, thr) else {
        return Some(());
    };
    let mut near = Vec::new();
    line.near(lo, hi, &mut near);
    if near.is_empty() {
        return Some(());
    }
    let newell = mesh.face_newell(FaceId(f));
    if hidden.is_some() && !view.front(newell) {
        return Some(());
    }
    let hs: Vec<u32> = mesh.face_halfedges(FaceId(f)).map(|h| h.0).collect();
    let n = hs.len();
    let vs: Vec<u32> = hs.iter().map(|&h| mesh.he[h as usize].from).collect();
    let poly: Vec<P2> = vs.iter().map(|&v| view.p(mesh.pos[v as usize])).collect();
    if area2(&poly).abs() <= 1e-6 * length(newell) as f64 {
        // Seen edge-on: the cut runs through it along the view.
        return edge_on_pieces(mesh, view, line, thr, f, &near, &hs, &vs, &poly, work, out);
    }
    let lift = |q: P2| -> [f64; 3] {
        let w = mean_value(&poly, q);
        let mut p = [0.0; 3];
        for (&v, &w) in vs.iter().zip(&w) {
            for (k, p) in p.iter_mut().enumerate() {
                *p += w * mesh.pos[v as usize][k] as f64;
            }
        }
        p
    };
    let mut hits: Vec<(f64, End)> = Vec::new();
    let mut on = vec![false; n];
    for &k in &near {
        let (q0, q1) = line.seg(k as usize);
        let sl = len2(sub2(q1, q0));
        hits.clear();
        let before = out.len();
        work.add(4 * n as u64, 0).then_some(())?;
        for i in 0..n {
            let (s, d) = nearest_on_seg(q0, q1, poly[i]);
            on[i] = d <= thr;
            if on[i] {
                hits.push((s, End::Vert(vs[i])));
            }
        }
        for i in 0..n {
            let j = (i + 1) % n;
            let e = hs[i] >> 1;
            let (ia, ib) = if hs[i] & 1 == 0 { (i, j) } else { (j, i) };
            let (a, b) = (poly[ia], poly[ib]);
            let mut ended = false;
            for (s, q) in [(0.0, q0), (1.0, q1)] {
                if let Some(t) = end_on_edge(a, b, q, thr) {
                    hits.push((s, End::Edge { e, t }));
                    ended = true;
                }
            }
            if ended || on[i] || on[j] {
                continue;
            }
            if let Some((t, s)) = seg_cross(a, b, q0, q1) {
                hits.push((s, End::Edge { e, t }));
            }
        }
        let outline_dist = |q: P2| {
            (0..n)
                .map(|i| nearest_on_seg(poly[i], poly[(i + 1) % n], q).1)
                .fold(f64::INFINITY, f64::min)
        };
        for (s, q, id) in [
            (0.0, q0, line.segs[k as usize].0),
            (1.0, q1, line.segs[k as usize].1),
        ] {
            if point_in_polygon(&poly, q) && outline_dist(q) > thr {
                hits.push((
                    s,
                    End::Inside {
                        key: id,
                        pos: lift(q),
                    },
                ));
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        let same = |a: &(f64, End), b: &(f64, End)| match (a.1, b.1) {
            (End::Vert(x), End::Vert(y)) => x == y,
            (End::Edge { e: x, .. }, End::Edge { e: y, .. }) => {
                x == y && (a.0 - b.0).abs() * sl <= thr
            }
            _ => false,
        };
        hits.dedup_by(|b, a| same(a, b));
        work.add((hits.len() * n) as u64, 0).then_some(())?;
        for w in hits.windows(2) {
            let m = lerp2(q0, q1, 0.5 * (w[0].0 + w[1].0));
            let along = along_edge(mesh, &hs, w[0].1, w[1].1);
            if !along && !point_in_polygon(&poly, m) {
                continue;
            }
            if hidden.is_some_and(|h| h.hides(lift(m))) {
                continue;
            }
            out.push(Piece {
                face: f,
                a: w[0].1,
                b: w[1].1,
                along,
            });
        }
        work.add(0, (out.len() - before) as u64).then_some(())?;
    }
    Some(())
}

/// Pieces through a face seen edge-on: where the line crosses it, a cut
/// along the view direction from edge to edge.
#[allow(clippy::too_many_arguments)]
fn edge_on_pieces(
    mesh: &Mesh,
    view: &View,
    line: &Outline,
    thr: f64,
    f: u32,
    near: &[u32],
    hs: &[u32],
    vs: &[u32],
    poly: &[P2],
    work: &SharedWork,
    out: &mut Vec<Piece>,
) -> Option<()> {
    let Some(frame) = Frame::of(mesh, f) else {
        return Some(());
    };
    let n = hs.len();
    // The line the face is seen as.
    let far = (0..n)
        .map(|i| sub2(poly[i], poly[0]))
        .max_by(|a, b| len2(*a).total_cmp(&len2(*b)))
        .expect("a face has corners");
    let own: Vec<P2> = vs
        .iter()
        .map(|&v| frame.p(mesh.pos[v as usize].map(|x| x as f64)))
        .collect();
    let w = view.w.map(|x| x as f64);
    let deep = |p: [f64; 3]| p[0] * w[0] + p[1] * w[1] + p[2] * w[2];
    let mut hits: Vec<(f64, End, P2)> = Vec::new();
    for &k in near {
        let (q0, q1) = line.seg(k as usize);
        let d = sub2(q1, q0);
        if cross2(d, far).abs() <= 1e-6 * len2(d) * len2(far) {
            continue;
        }
        hits.clear();
        let before = out.len();
        work.add(2 * n as u64, 0).then_some(())?;
        let on: Vec<bool> = (0..n)
            .map(|i| nearest_on_seg(q0, q1, poly[i]).1 <= thr)
            .collect();
        for i in 0..n {
            if on[i] {
                let p = mesh.pos[vs[i] as usize].map(|x| x as f64);
                hits.push((deep(p), End::Vert(vs[i]), own[i]));
            }
            let j = (i + 1) % n;
            if on[i] || on[j] {
                continue;
            }
            let e = hs[i] >> 1;
            let (ia, ib) = if hs[i] & 1 == 0 { (i, j) } else { (j, i) };
            if let Some((t, _)) = seg_cross(poly[ia], poly[ib], q0, q1) {
                let p = edge_point(mesh, e, t);
                hits.push((deep(p), End::Edge { e, t }, frame.p(p)));
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        work.add((hits.len() * n) as u64, 0).then_some(())?;
        for x in hits.windows(2) {
            let m = lerp2(x[0].2, x[1].2, 0.5);
            let along = along_edge(mesh, hs, x[0].1, x[1].1);
            if along || point_in_polygon(&own, m) {
                out.push(Piece {
                    face: f,
                    a: x[0].1,
                    b: x[1].1,
                    along,
                });
            }
        }
        work.add(0, (out.len() - before) as u64).then_some(())?;
    }
    Some(())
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
        let vs: Vec<u32> = mesh.face_vertices(id).map(|v| v.0).collect();
        let poly: Vec<P2> = vs.iter().map(|&v| view.p(mesh.pos[v as usize])).collect();
        let q = if area2(&poly).abs() <= 1e-6 * length(newell) as f64 {
            let k = 1.0 / vs.len() as f64;
            poly.iter()
                .fold([0.0; 2], |a, p| [a[0] + p[0] * k, a[1] + p[1] * k])
        } else {
            match interior_point(&poly) {
                Some(q) => q,
                None => return false,
            }
        };
        if !line.inside(q) {
            return false;
        }
        hidden.is_none_or(|h| {
            let w = mean_value(&poly, q);
            let mut p = [0.0; 3];
            for (&v, &w) in vs.iter().zip(&w) {
                for (k, p) in p.iter_mut().enumerate() {
                    *p += w * mesh.pos[v as usize][k] as f64;
                }
            }
            !h.hides(p)
        })
    });
    (0..is_in.len())
        .filter(|&f| is_in[f])
        .map(|f| FaceId(f as u32))
        .collect()
}
