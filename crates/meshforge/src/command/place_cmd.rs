//! `place`, `align` and `check_contacts`: putting parts on or next to other
//! parts, and the lint that ends a build by failing on floating parts.
//!
//! `place` versus `snap_to_surface`: `snap_to_surface` moves one anchor
//! point to the *closest* surface point, in any direction (a button on a
//! curved chest, a clump on a head). `place` drops the whole object along
//! a direction (down by default) and rests its *footprint* on the surface:
//! a house on terrain, a deck across banks, a rail on a deck.

use super::contact_geo::{
    add, basis, boxes_near, closest, crossing, d3, dot, f3, hull2, in_hull, len, mul, seg_cross2,
    contains_open, spread, sub, sunk_point, support, sweep, unit, Geo, V,
};
use super::fit_cmd::rotation_between;
use super::types::*;
use super::{has_normals, strip_normals, Saved, Session};
use serde_json::{json, Value};

/// Default `check_contacts` tolerance (world units).
pub(crate) const DEFAULT_TOLERANCE: f32 = 0.002;
/// Most pairs `check_contacts` lists.
pub(crate) const MAX_PAIRS: usize = 1024;
/// Failures (and warnings of a kind) `check_contacts` lists: with many
/// objects at one place there are as many as the square of their number.
const MAX_LISTED: usize = 100;
/// Most contact points `place` reports.
const MAX_CONTACT_POINTS: usize = 4;
/// Interior grid samples per side of a footprint.
const GRID: usize = 6;
/// Extra samples along each footprint edge (besides exact crossings).
const EDGE_SAMPLES: usize = 4;

/// The base of an object seen along `d`: its footprint and base plane.
struct Footprint {
    /// Level of the object's most advanced point along `d`.
    hb: f64,
    /// Convex hull of the base points in the `(u, v)` plane.
    hull: Vec<[f64; 2]>,
    /// Centroid of the base points.
    center: V,
    /// Extent of the object along `d`.
    height: f64,
    /// The object's own down axis (`d`, or `d` turned with the object).
    down: V,
    /// The base plane: `dot(p, down) = level`.
    level: f64,
}

/// Base points are the vertices within a sliver of the lowest level along
/// `down`; the footprint is their outline seen along `d`.
fn footprint(g: &Geo, d: V, down: V, u: V, v: V) -> Footprint {
    let mut hb = f64::NEG_INFINITY;
    let mut ht = f64::INFINITY;
    let mut lb = f64::NEG_INFINITY;
    let mut lt = f64::INFINITY;
    for &i in &g.verts {
        let p = g.p(i);
        let h = dot(p, d);
        hb = hb.max(h);
        ht = ht.min(h);
        let l = dot(p, down);
        lb = lb.max(l);
        lt = lt.min(l);
    }
    let band = ((lb - lt) * 0.005).max(g.diag() * 1e-6);
    let mut pts = Vec::new();
    let mut c = [0.0; 3];
    for &i in &g.verts {
        let p = g.p(i);
        if dot(p, down) >= lb - band {
            pts.push([dot(p, u), dot(p, v)]);
            c = add(c, p);
        }
    }
    let n = pts.len().max(1) as f64;
    Footprint {
        hb,
        hull: hull2(pts),
        center: mul(c, 1.0 / n),
        height: hb - ht,
        down,
        level: lb,
    }
}

impl Footprint {
    /// Level along `d` of the base plane over footprint point `s`.
    fn base_at(&self, s: [f64; 2], d: V, u: V, v: V) -> f64 {
        let q = add(mul(u, s[0]), mul(v, s[1]));
        let k = dot(d, self.down);
        if k.abs() < 1e-6 {
            return self.hb;
        }
        (self.level - dot(q, self.down)) / k
    }
}

/// What lies under a footprint.
struct Ground {
    /// Per sample: the surface point, its level along `d`, the triangle,
    /// the footprint point.
    hits: Vec<(V, f64, u32, [f64; 2])>,
    /// Footprint corners with no surface under them.
    missed_corners: usize,
    corners: usize,
}

/// Level along `d` of the side of `g`'s box facing against `d` (its top).
fn top_level(g: &Geo, d: V) -> f64 {
    let (lo, hi) = (d3(g.bbox.min), d3(g.bbox.max));
    let mut m = f64::INFINITY;
    for k in 0..8 {
        let c = [
            if k & 1 == 0 { lo[0] } else { hi[0] },
            if k & 2 == 0 { lo[1] } else { hi[1] },
            if k & 4 == 0 { lo[2] } else { hi[2] },
        ];
        m = m.min(dot(c, d));
    }
    m
}

/// The top surface of `target` (seen against `d`) under the footprint:
/// exact for a triangle mesh, because the highest and lowest points of a
/// piecewise-linear surface over a convex polygon lie at the polygon's
/// corners, at the surface's vertices inside it, or where its edges cross
/// the polygon's sides, and all of those are sampled (plus a grid).
fn ground_under(target: &Geo, fp: &Footprint, d: V, u: V, v: V, obj_top: f64) -> Ground {
    let scale = target.diag().max(fp.height).max(1e-9);
    let start = top_level(target, d).min(obj_top) - scale * 1e-3 - 1e-6;
    let far = {
        let (lo, hi) = (d3(target.bbox.min), d3(target.bbox.max));
        let mut m = f64::NEG_INFINITY;
        for k in 0..8 {
            let c = [
                if k & 1 == 0 { lo[0] } else { hi[0] },
                if k & 2 == 0 { lo[1] } else { hi[1] },
                if k & 4 == 0 { lo[2] } else { hi[2] },
            ];
            m = m.max(dot(c, d));
        }
        m - start + scale * 1e-3 + 1e-6
    };
    let at = |s: [f64; 2], h: f64| add(add(mul(u, s[0]), mul(v, s[1])), mul(d, h));
    let h = &fp.hull;
    let mut samples: Vec<[f64; 2]> = h.clone();
    let corners = h.len();
    // Footprint sides: evenly spaced points and every crossing with a
    // surface edge.
    let sides = if h.len() >= 3 {
        h.len()
    } else {
        h.len().saturating_sub(1)
    };
    for i in 0..sides {
        let a = h[i];
        let b = h[(i + 1) % h.len()];
        for k in 1..=EDGE_SAMPLES {
            let s = k as f64 / (EDGE_SAMPLES + 1) as f64;
            samples.push([a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s]);
        }
        let lo = at(a, start);
        let hi = at(b, start + far);
        let mut bl = lo;
        let mut bh = hi;
        for p in [at(a, start + far), at(b, start)] {
            for k in 0..3 {
                bl[k] = bl[k].min(p[k]);
                bh[k] = bh[k].max(p[k]);
            }
        }
        for k in 0..3 {
            let (x, y) = (lo[k].min(hi[k]), lo[k].max(hi[k]));
            bl[k] = bl[k].min(x);
            bh[k] = bh[k].max(y);
        }
        for t in target.tris_in_box(bl, bh) {
            let tv = target.tris[t as usize];
            for (i, j) in [(0, 1), (1, 2), (2, 0)] {
                let p = target.p(tv[i]);
                let q = target.p(tv[j]);
                let c = [dot(p, u), dot(p, v)];
                let e = [dot(q, u), dot(q, v)];
                if let Some(s) = seg_cross2(a, b, c, e) {
                    samples.push([a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s]);
                }
            }
        }
    }
    if h.len() >= 3 {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in h {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let eps = ((hi[0] - lo[0]) + (hi[1] - lo[1])) * 1e-9;
        for &i in &target.verts {
            let p = target.p(i);
            let s = [dot(p, u), dot(p, v)];
            if s[0] >= lo[0]
                && s[0] <= hi[0]
                && s[1] >= lo[1]
                && s[1] <= hi[1]
                && in_hull(h, s, eps)
            {
                samples.push(s);
            }
        }
        for gi in 0..GRID {
            for gj in 0..GRID {
                let s = [
                    lo[0] + (hi[0] - lo[0]) * (gi as f64 + 0.5) / GRID as f64,
                    lo[1] + (hi[1] - lo[1]) * (gj as f64 + 0.5) / GRID as f64,
                ];
                if in_hull(h, s, eps) {
                    samples.push(s);
                }
            }
        }
    }
    let mut hits = Vec::with_capacity(samples.len());
    let mut missed_corners = 0;
    for (k, s) in samples.iter().enumerate() {
        let o = at(*s, start);
        match target.first_hit(o, d, far) {
            Some((t, tri)) => hits.push((add(o, mul(d, t)), start + t, tri, *s)),
            None if k < corners => missed_corners += 1,
            None => {}
        }
    }
    Ground {
        hits,
        missed_corners,
        corners,
    }
}

/// `full` drop: how far along `d` the object must move so its base reaches
/// the lowest surface under its footprint, the deciding points, and how far
/// the surface rises above that within the footprint.
struct FullDrop {
    t: f64,
    points: Vec<V>,
    rise: f64,
    missed_corners: usize,
    corners: usize,
    /// The object's extent along the drop direction.
    height: f64,
}

fn drop_full(obj: &Geo, target: &Geo, d: V, down: V) -> Option<FullDrop> {
    let (u, v) = basis(d);
    let fp = footprint(obj, d, down, u, v);
    let g = ground_under(target, &fp, d, u, v, fp.hb - fp.height);
    // How far the base must move at each sample to reach the surface.
    let need: Vec<f64> = g
        .hits
        .iter()
        .map(|h| h.1 - fp.base_at(h.3, d, u, v))
        .collect();
    let t = need.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !t.is_finite() {
        return None;
    }
    let least = need.iter().copied().fold(f64::INFINITY, f64::min);
    let tol = (target.diag().max(fp.height)) * 1e-9;
    let mut points: Vec<V> = Vec::new();
    for (h, n) in g.hits.iter().zip(&need) {
        if *n >= t - tol && points.iter().all(|p| len(sub(*p, h.0)) > tol * 1e3) {
            points.push(h.0);
            if points.len() == MAX_CONTACT_POINTS {
                break;
            }
        }
    }
    Some(FullDrop {
        t,
        points,
        rise: t - least,
        missed_corners: g.missed_corners,
        corners: g.corners,
        height: fp.height,
    })
}

/// `first` drop: how far along `d` the object moves before it first
/// touches `target` (it starts above `target` if it is in it now).
fn drop_first(obj: &Geo, target: &Geo, d: V) -> Option<(f64, V)> {
    let (u, v) = basis(d);
    let fp = footprint(obj, d, d, u, v);
    let scale = target.diag().max(fp.height).max(1e-9);
    let lift = (fp.hb - top_level(target, d) + scale * 1e-3).max(0.0);
    let off = mul(d, -lift);
    let t_max = lift + target.diag() + fp.height + scale;
    let (t, p) = sweep(obj, off, target, d, t_max)?;
    Some((t - lift, p))
}

/// Average upward (against `d`) normal of the surface under the footprint.
fn ground_normal(obj: &Geo, target: &Geo, d: V) -> Option<V> {
    let (u, v) = basis(d);
    let fp = footprint(obj, d, d, u, v);
    let g = ground_under(target, &fp, d, u, v, fp.hb - fp.height);
    let mut n = [0.0; 3];
    for h in &g.hits {
        let tn = target.tri_normal(h.2);
        n = add(n, if dot(tn, d) > 0.0 { mul(tn, -1.0) } else { tn });
    }
    let l = len(n);
    (l > 0.0).then(|| mul(n, 1.0 / l))
}

/// A rigid move: `p -> R (p - c) + c + t`.
#[derive(Clone, Copy)]
struct Rigid {
    r: Option<[[f64; 3]; 3]>,
    c: V,
    t: V,
}

impl Rigid {
    fn apply(&self, p: V) -> V {
        match self.r {
            None => add(p, self.t),
            Some(r) => {
                let q = sub(p, self.c);
                let mut o = [0.0; 3];
                for (i, row) in r.iter().enumerate() {
                    o[i] = row[0] * q[0] + row[1] * q[1] + row[2] * q[2];
                }
                add(add(o, self.c), self.t)
            }
        }
    }
}

fn names_of(field: &str, l: NameList) -> Result<Vec<String>, CommandError> {
    let v = match l {
        NameList::One(n) if n == "*" => {
            return Err(CommandError::invalid_with(
                field,
                "\"*\" is not allowed here",
                "an object name or a list of names",
                "name the surface to rest on, e.g. \"terrain\" or [\"bank_l\",\"bank_r\"]",
            ))
        }
        NameList::One(n) => vec![n],
        NameList::Many(v) => v,
    };
    if v.is_empty() {
        return Err(CommandError::invalid(
            field,
            "must name at least one object",
        ));
    }
    let mut out: Vec<String> = Vec::new();
    for n in v {
        if !out.contains(&n) {
            out.push(n);
        }
    }
    Ok(out)
}

fn finite(field: &str, x: f32, example: &str) -> Result<(), CommandError> {
    if x.is_finite() && super::in_coord_range(x) {
        Ok(())
    } else {
        Err(CommandError::invalid_with(
            field,
            format!("must be a finite number within ±1e9, got {x}"),
            example,
            super::COORD_HINT,
        ))
    }
}

impl Session {
    /// `with` names: existing, distinct, not `object` or a target.
    fn movers(
        &self,
        object: &str,
        others: &[String],
        with: Option<Vec<String>>,
    ) -> Result<Vec<usize>, CommandError> {
        let mut out = vec![self.require(object)?];
        for n in with.unwrap_or_default() {
            let i = self.require(&n)?;
            if n == object || others.contains(&n) {
                return Err(CommandError::invalid_with(
                    "with",
                    format!("'{n}' is the object or the target itself"),
                    "other objects to move along",
                    "list only the parts that ride along (rails on a deck)",
                ));
            }
            if !out.contains(&i) {
                out.push(i);
            }
        }
        Ok(out)
    }

    /// Applies `m` to the cages of `idxs` (saving them for undo).
    fn move_rigid(&mut self, tx: &mut Vec<Saved>, idxs: &[usize], m: Rigid) -> usize {
        let mut moved = 0;
        // Frames and children follow (p -> R p + c - R c + t).
        let mut a = crate::scene_graph::Affine::IDENTITY;
        if let Some(r) = m.r {
            a.m = r;
        }
        a.t = m.apply([0.0; 3]);
        for &i in idxs {
            self.moves.push((self.objects[i].name.clone(), a));
        }
        for &i in idxs {
            // An animal keeps the normals it was made with.
            if self.objects[i].creature.is_some() {
                let name = self.objects[i].name.clone();
                self.save_object(tx, &name);
                let mesh = &mut self.obj_mut(i).mesh;
                crate::scene_graph::transform_mesh(mesh, &a);
                moved += mesh.num_vertices();
                continue;
            }
            let turn = m.r.is_some();
            let keyed = turn && crate::shape_keys::has_offsets(&self.objects[i].mesh);
            if turn && (keyed || has_normals(&self.objects[i].mesh)) {
                let name = self.objects[i].name.clone();
                self.save_object(tx, &name);
            } else {
                self.save_positions(tx, i);
            }
            let mesh = &mut self.obj_mut(i).mesh;
            let vs: Vec<_> = mesh.vertices().collect();
            moved += vs.len();
            for vtx in vs {
                let p = mesh.position(vtx);
                let q = match m.r {
                    None => {
                        let t = f3(m.t);
                        [p[0] + t[0], p[1] + t[1], p[2] + t[2]]
                    }
                    Some(_) => f3(m.apply(d3(p))),
                };
                mesh.set_position(vtx, q);
            }
            if let (true, Some(r)) = (keyed, m.r) {
                // Shape-key offsets turn with the object.
                let lin: [[f32; 3]; 3] = core::array::from_fn(|a| core::array::from_fn(|b| r[a][b] as f32));
                crate::shape_keys::transform_offsets(mesh, &lin, None);
            }
            if turn {
                strip_normals(mesh);
            }
        }
        moved
    }

    fn geo_of(&self, idx: usize, field: &str) -> Result<Geo, CommandError> {
        let o = &self.objects[idx];
        Geo::new(&o.evaluated()).ok_or_else(|| {
            CommandError::invalid_with(
                field,
                format!("'{}' has no faces", o.name),
                "an object with faces",
                "build or import it first",
            )
        })
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn place(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        on: NameList,
        at: Option<[f32; 2]>,
        sink: Option<f32>,
        align_normal: Option<bool>,
        direction: Option<[f32; 3]>,
        contact: Option<PlaceContact>,
        with: Option<Vec<String>>,
    ) -> Result<CommandResult, CommandError> {
        let targets = names_of("on", on)?;
        let idx = self.require(&object)?;
        let mut tidx = Vec::new();
        for t in &targets {
            let i = self.require(t)?;
            if i == idx {
                return Err(CommandError::invalid_with(
                    "on",
                    format!("'{object}' cannot be placed on itself"),
                    "another object",
                    format!("name the surface to rest '{object}' on (terrain, a deck, a table)"),
                ));
            }
            tidx.push(i);
        }
        let movers = self.movers(&object, &targets, with)?;
        let sink = sink.unwrap_or(0.0);
        finite("sink", sink, "a distance, e.g. 0.03")?;
        let mut warnings = Vec::new();
        if sink < 0.0 {
            warnings.push(format!(
                "place: sink {sink} is negative, so '{object}' is left {} above the surface (check_contacts will report it floating unless the gap is within its tolerance)",
                r4(-sink)
            ));
        }
        let d = match direction {
            None => [0.0, -1.0, 0.0],
            Some(dir) => unit(dir).ok_or_else(|| {
                CommandError::invalid_with(
                    "direction",
                    "must be a non-zero, finite vector",
                    "[x, y, z], e.g. [0,-1,0] (down)",
                    "",
                )
            })?,
        };
        if at.is_some() && d[1].abs() < 1.0 - 1e-6 {
            return Err(CommandError::invalid_with(
                "at",
                "works only with a vertical direction",
                "omit at, or drop along [0,-1,0]",
                "move the object first with transform, then place it",
            ));
        }
        if let Some(a) = at {
            if !a.iter().all(|x| x.is_finite()) {
                return Err(CommandError::invalid("at", "must be finite numbers"));
            }
        }
        let contact = contact.unwrap_or(PlaceContact::Full);
        let meshes: Vec<_> = tidx.iter().map(|&i| self.objects[i].evaluated()).collect();
        let refs: Vec<&crate::Mesh> = meshes.iter().map(|m| m.as_ref()).collect();
        let target = Geo::from_meshes(&refs).ok_or_else(|| {
            CommandError::invalid_with(
                "on",
                format!("'{}' has no faces", targets.join("', '")),
                "an object with faces",
                "build or import the surface first",
            )
        })?;
        let obj0 = self.geo_of(idx, "object")?;
        // 1. `at`: centre the box over [x, z].
        let mut t_at = [0.0; 3];
        if let Some(a) = at {
            let c = d3(obj0.bbox.center());
            t_at = [a[0] as f64 - c[0], 0.0, a[1] as f64 - c[2]];
        }
        let mut obj = if t_at == [0.0; 3] {
            obj0
        } else {
            obj0.map(|p| add(p, t_at))
        };
        // 2. align_normal: tilt the up side onto the surface normal.
        let (u, v) = basis(d);
        let mut rot: Option<[[f64; 3]; 3]> = None;
        let mut rot_deg = None;
        let center = footprint(&obj, d, d, u, v).center;
        let mut down = d;
        if align_normal.unwrap_or(false) {
            let n = ground_normal(&obj, &target, d)
                .ok_or_else(|| not_over(&object, &targets, &obj, &target))?;
            // `n` is a unit vector here, so there is always a rotation.
            let (r, deg) = rotation_between(f3(mul(d, -1.0)), f3(n)).ok_or_else(|| {
                CommandError::Internal {
                    reason: "no rotation onto a unit surface normal".into(),
                }
            })?;
            rot_deg = Some(deg);
            if deg > 0.0 {
                let r64 = r.map(|row| row.map(|x| x as f64));
                let m = Rigid {
                    r: Some(r64),
                    c: center,
                    t: [0.0; 3],
                };
                obj = obj.map(|p| m.apply(p));
                rot = Some(r64);
                // The object's own down axis turned with it: onto -n.
                down = mul(n, -1.0);
            }
        }
        // 3. The drop.
        let mut info = PlacementInfo {
            on: targets.clone(),
            sink: Some(sink),
            rotation_deg: rot_deg,
            ..Default::default()
        };
        let t = match contact {
            PlaceContact::Full => {
                let f = drop_full(&obj, &target, d, down)
                    .ok_or_else(|| not_over(&object, &targets, &obj, &target))?;
                info.contact_points = f.points.iter().map(|p| f3(*p)).collect();
                info.embed_max = Some((f.rise + sink as f64) as f32);
                info.missed = f.missed_corners;
                // The footprint is the base's outline: legs or a span over a
                // dip go down to the dip, so the high side buries them.
                if f.rise > 0.5 * f.height {
                    warnings.push(format!(
                        "place: the ground under '{object}' rises {} within its footprint, more than half its height {}, so its high side is buried that deep (legs or a span over a dip sink into the higher ground); \"contact\":\"first\" rests it on the highest point instead",
                        r4(f.rise as f32),
                        r4(f.height as f32)
                    ));
                }
                if f.missed_corners > 0 {
                    warnings.push(format!(
                        "place: {} of {} footprint corners of '{object}' have nothing of '{}' under them (they overhang)",
                        f.missed_corners,
                        f.corners,
                        targets.join("', '")
                    ));
                }
                f.t
            }
            PlaceContact::First => {
                let (t, p) = drop_first(&obj, &target, d)
                    .ok_or_else(|| not_over(&object, &targets, &obj, &target))?;
                info.contact_points = vec![f3(add(p, mul(d, sink as f64)))];
                t
            }
        };
        if contact == PlaceContact::Full {
            // Contact points sit where the base ends up (sink below them).
            for p in &mut info.contact_points {
                *p = f3(add(d3(*p), mul(d, sink as f64)));
            }
        }
        info.gap_closed = Some(t as f32);
        let t_drop = mul(d, t + sink as f64);
        // Compose: at, then the turn about `center` (found after at), then
        // the drop: R (p + t_at - c) + c + t_drop = R (p - c') + c' + T with
        // c' = c - t_at and T = t_at + t_drop. The base centre moves by T.
        let total = add(t_at, t_drop);
        let m = Rigid {
            r: rot,
            c: sub(center, t_at),
            t: total,
        };
        info.moved = f3(total);
        let moved = self.move_rigid(tx, &movers, m);
        let mut res = self.base_result(op, idx);
        res.moved_vertices = Some(moved);
        res.changed_objects = movers
            .iter()
            .map(|&i| self.objects[i].name.clone())
            .collect();
        res.placement = Some(info);
        res.warnings = warnings;
        Ok(res)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn align(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        to: String,
        axis: Axis,
        mode: Option<BoxAnchor>,
        target_mode: Option<BoxAnchor>,
        offset: Option<f32>,
        with: Option<Vec<String>>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let ti = self.require(&to)?;
        if idx == ti {
            return Err(CommandError::invalid_with(
                "to",
                format!("'{object}' cannot be aligned to itself"),
                "another object",
                "name the object to line up with",
            ));
        }
        let movers = self.movers(&object, std::slice::from_ref(&to), with)?;
        let offset = offset.unwrap_or(0.0);
        finite("offset", offset, "a distance, e.g. 0.01")?;
        let mode = mode.unwrap_or(BoxAnchor::Center);
        let target_mode = target_mode.unwrap_or(mode);
        let k = match axis {
            Axis::X => 0,
            Axis::Y => 1,
            Axis::Z => 2,
        };
        let a = self.geo_of(idx, "object")?.bbox;
        let b = self.geo_of(ti, "to")?.bbox;
        let pick = |bb: &crate::math::Aabb, m: BoxAnchor| -> f64 {
            match m {
                BoxAnchor::Min => bb.min[k] as f64,
                BoxAnchor::Max => bb.max[k] as f64,
                BoxAnchor::Center => (bb.min[k] as f64 + bb.max[k] as f64) * 0.5,
            }
        };
        let delta = pick(&b, target_mode) + offset as f64 - pick(&a, mode);
        let mut t = [0.0; 3];
        t[k] = delta;
        let moved = self.move_rigid(
            tx,
            &movers,
            Rigid {
                r: None,
                c: [0.0; 3],
                t,
            },
        );
        let mut res = self.base_result(op, idx);
        res.moved_vertices = Some(moved);
        res.changed_objects = movers
            .iter()
            .map(|&i| self.objects[i].name.clone())
            .collect();
        res.placement = Some(PlacementInfo {
            on: vec![to],
            moved: f3(t),
            ..Default::default()
        });
        Ok(res)
    }

    #[inline(never)]
    pub(super) fn check_contacts(
        &self,
        op: &str,
        objects: Option<NameList>,
        ground: Option<String>,
        tolerance: Option<f32>,
        require: Option<ContactRequire>,
        limit: Option<usize>,
    ) -> Result<CommandResult, CommandError> {
        let tol = tolerance.unwrap_or(DEFAULT_TOLERANCE);
        if !(tol.is_finite() && tol >= 0.0) {
            return Err(CommandError::invalid_with(
                "tolerance",
                format!("must be a finite number >= 0, got {tol}"),
                ">= 0",
                "surfaces closer than this touch; 0.002 (2 mm) suits metre-scale scenes",
            ));
        }
        let limit = limit.unwrap_or(64);
        if !(1..=MAX_PAIRS).contains(&limit) {
            return Err(CommandError::invalid_with(
                "limit",
                format!("must be in 1..={MAX_PAIRS}, got {limit}"),
                format!("1..={MAX_PAIRS}"),
                "",
            ));
        }
        let mut idx: Vec<usize> = match objects {
            None => (0..self.objects.len()).collect(),
            Some(NameList::One(n)) if n == "*" => (0..self.objects.len()).collect(),
            Some(NameList::One(n)) => vec![self.require(&n)?],
            Some(NameList::Many(ns)) => ns
                .iter()
                .map(|n| self.require(n))
                .collect::<Result<_, _>>()?,
        };
        let gidx = match &ground {
            Some(g) => {
                let i = self.require(g)?;
                if !idx.contains(&i) {
                    idx.push(i);
                }
                Some(i)
            }
            None => None,
        };
        let mut seen = Vec::new();
        idx.retain(|i| {
            let fresh = !seen.contains(i);
            seen.push(*i);
            fresh
        });
        let mut warnings = Vec::new();
        let mut names = Vec::new();
        let mut geos = Vec::new();
        let mut gpos = None;
        for &i in &idx {
            let o = &self.objects[i];
            match Geo::new(&o.evaluated()) {
                Some(g) => {
                    if Some(i) == gidx {
                        gpos = Some(geos.len());
                    }
                    names.push(o.name.clone());
                    geos.push(g);
                }
                None if Some(i) == gidx => {
                    return Err(CommandError::invalid_with(
                        "ground",
                        format!("'{}' has no faces", o.name),
                        "an object with faces",
                        "name the terrain or floor object, or leave ground out for the plane y = 0",
                    ))
                }
                None => warnings.push(format!(
                    "check_contacts: '{}' has no faces; skipped",
                    o.name
                )),
            }
        }
        let n = geos.len();
        let ground_name = gpos.map_or_else(|| "y=0".to_string(), |g| names[g].clone());
        let tol64 = tol as f64;
        // Pairs with near boxes, classified. There can be as many as the
        // square of the objects, so only those that the reply names are kept;
        // `held` joins the objects that hold each other.
        let mut held: Vec<usize> = (0..n).collect();
        fn root(held: &mut [usize], mut i: usize) -> usize {
            while held[i] != i {
                held[i] = held[held[i]];
                i = held[i];
            }
            i
        }
        let mut info = ContactsInfo {
            objects: n,
            ground: ground_name.clone(),
            tolerance: tol,
            ..Default::default()
        };
        // Intersecting pairs without the ground: how many, and the first.
        let mut crossed = 0;
        let mut first_crossed: Vec<(usize, usize, V)> = Vec::new();
        let min_support = require.and_then(|r| r.min_support).unwrap_or(0.0);
        if !(min_support.is_finite() && min_support >= 0.0) {
            return Err(CommandError::invalid_with(
                "require.min_support",
                format!("must be a finite number >= 0, got {min_support}"),
                ">= 0",
                "the least spread of a contact that holds a part up, e.g. 0.05",
            ));
        }
        let ms = min_support as f64;
        // Contacts too thin to hold a part up, by object: how many, and the
        // first others.
        let mut weak: Vec<(usize, Vec<usize>)> = vec![(0, Vec::new()); n];
        let mut thin = |x: usize, other: usize| {
            weak[x].0 += 1;
            if weak[x].1.len() < MAX_LISTED {
                weak[x].1.push(other);
            }
        };
        let mut open = 0;
        for i in 0..n {
            for j in i + 1..n {
                if !boxes_near(&geos[i].bbox, &geos[j].bbox, tol) {
                    continue;
                }
                let (a, b) = (&geos[i], &geos[j]);
                let sunk = || {
                    crossing(a, b, tol64)
                        .or_else(|| sunk_point(a, b, tol64))
                        .or_else(|| sunk_point(b, a, tol64))
                };
                let mut sup = None;
                let (kind, dist) = if let Some(x) = sunk() {
                    if Some(i) != gpos && Some(j) != gpos {
                        crossed += 1;
                        if first_crossed.len() < MAX_LISTED {
                            first_crossed.push((i, j, x));
                        }
                    }
                    ("intersecting", 0.0)
                } else {
                    let (dd, _, _) = closest(a, b, f64::INFINITY);
                    if dd <= tol64 {
                        sup = Some(support(a, b, tol64));
                        ("contact", dd)
                    } else {
                        let pair = if contains_open(a, b) {
                            Some((i, j))
                        } else if contains_open(b, a) {
                            Some((j, i))
                        } else {
                            None
                        };
                        if let Some((o, x)) = pair {
                            open += 1;
                            if open <= MAX_LISTED {
                                warnings.push(format!("check_contacts: '{}' is open, so whether '{}' inside its box is inside it cannot be told (only closed meshes contain); it counts as a gap", names[o], names[x]));
                            }
                        }
                        ("gap", dd)
                    }
                };
                match kind {
                    "contact" => info.contact += 1,
                    "intersecting" => info.intersecting += 1,
                    _ => info.gap += 1,
                }
                let holds = match (kind, sup) {
                    ("intersecting", _) => true,
                    ("contact", Some((_, sp))) => {
                        let ok = sp >= ms;
                        if !ok {
                            thin(i, j);
                            thin(j, i);
                        }
                        ok
                    }
                    _ => false,
                };
                if holds {
                    let (a, b) = (root(&mut held, i), root(&mut held, j));
                    held[a.max(b)] = a.min(b);
                }
                if info.pairs.len() < limit {
                    info.pairs.push(ContactPair {
                        a: names[i].clone(),
                        b: names[j].clone(),
                        kind: kind.into(),
                        distance: dist as f32,
                        support: sup.map(|s| s.0),
                        spread: sup.map(|s| s.1 as f32),
                    });
                }
            }
        }
        if open > MAX_LISTED {
            warnings.push(format!(
                "check_contacts: {} more pairs with an open object like these",
                open - MAX_LISTED
            ));
        }
        // Grounded: connected to the ground object, or standing on y = 0
        // (its lowest point within the tolerance of it, its top not buried,
        // and with min_support, its points there spread that far).
        let mut grounded = vec![false; n];
        let standing: Vec<usize> = match gpos {
            Some(g) => vec![g],
            None => (0..n)
                .filter(|&i| {
                    let g = &geos[i];
                    if g.bbox.min[1] > tol || g.bbox.max[1] < -tol {
                        return false;
                    }
                    let low: Vec<V> = g
                        .verts
                        .iter()
                        .map(|&v| g.p(v))
                        .filter(|p| p[1] <= tol64)
                        .collect();
                    // Through the plane: held all along the cut.
                    g.bbox.min[1] < -tol || spread(&low) >= ms
                })
                .collect(),
        };
        for s in standing {
            grounded[root(&mut held, s)] = true;
        }
        // The objects that hold each other, by the first of them.
        let mut groups: Vec<Vec<usize>> = vec![Vec::new(); n];
        for i in 0..n {
            let r = root(&mut held, i);
            grounded[i] = grounded[r];
            groups[r].push(i);
        }
        // Floating groups, each with a base; the reply names their objects in
        // the order of the call.
        let mut floating: Vec<Option<FloatingInfo>> = vec![None; n];
        for members in groups {
            let Some(&s) = members.first().filter(|&&s| !grounded[s]) else {
                continue;
            };
            let base = *members
                .iter()
                .min_by(|&&a, &&b| {
                    geos[a].bbox.min[1]
                        .total_cmp(&geos[b].bbox.min[1])
                        .then(a.cmp(&b))
                })
                .unwrap_or(&s);
            let riders: Vec<String> = members
                .iter()
                .filter(|&&m| m != base)
                .map(|&m| names[m].clone())
                .collect();
            let fl = self.floating_fix(&geos, &names, &grounded, gpos, base, &riders, tol64);
            for &m in &members {
                let entry = if m == base {
                    fl.clone()
                } else {
                    FloatingInfo {
                        object: names[m].clone(),
                        gap: fl.gap,
                        below: fl.below.clone(),
                        group: Some(names[base].clone()),
                        fix: None,
                        weak: Vec::new(),
                    }
                };
                let mut entry = entry;
                let (all, first) = &weak[m];
                entry.weak = first.iter().map(|&y| names[y].clone()).collect();
                if *all > first.len() {
                    let more = all - first.len();
                    entry.weak.push(format!("and {more} more"));
                }
                floating[m] = Some(entry);
            }
        }
        info.floating = floating.into_iter().flatten().collect();
        let mut res = CommandResult {
            op: op.into(),
            ..Default::default()
        };
        res.warnings = warnings;
        if let Some(req) = require {
            let mut fails = Vec::new();
            let mut total = 0;
            // The list of floating objects is cut.
            let mut sorted = false;
            let mut why = Vec::new();
            if let Some(max) = req.floating {
                if info.floating.len() > max {
                    why.push(format!(
                        "{} floating object{} (allowed {max})",
                        info.floating.len(),
                        if info.floating.len() == 1 { "" } else { "s" }
                    ));
                    total += info.floating.len();
                    // Cut, the list has the ones with a fix first.
                    sorted = info.floating.len() > MAX_LISTED;
                    let (first, rest): (Vec<_>, Vec<_>) =
                        info.floating.iter().partition(|f| !sorted || f.fix.is_some());
                    let order = first.into_iter().chain(rest);
                    fails.extend(order.take(MAX_LISTED).map(|f| CheckFailure {
                        object: f.object.clone(),
                        problem: "floating".into(),
                        detail: floating_detail(f),
                        fix: f.fix.clone(),
                    }));
                }
            }
            if let Some(max) = req.intersecting {
                if crossed > max {
                    why.push(format!(
                        "{crossed} intersecting pair{} (allowed {max}; pairs with the ground do not count)",
                        if crossed == 1 { "" } else { "s" }
                    ));
                    total += crossed;
                    let room = MAX_LISTED - fails.len();
                    for &(i, j, x) in first_crossed.iter().take(room) {
                        let p = f3(x);
                        fails.push(CheckFailure {
                            object: names[i].clone(),
                            problem: "intersecting".into(),
                            detail: format!(
                                "{} intersects {} near [{}, {}, {}]: move one out (align, or place {} on {})",
                                names[i], names[j], r4(p[0]), r4(p[1]), r4(p[2]), names[i], names[j]
                            ),
                            fix: None,
                        });
                    }
                }
            }
            if !why.is_empty() {
                let cut = if total > fails.len() {
                    let first = if sorted { ", any with a fix first" } else { "" };
                    format!("failures lists only {MAX_LISTED} of {total}{first}; ")
                } else {
                    String::new()
                };
                return Err(CommandError::CheckFailed {
                    op: op.into(),
                    reason: why.join(", "),
                    hint: format!("{cut}run each failure's fix (or move the part yourself), then check_contacts again; name the terrain with \"ground\" if it is not the plane y = 0"),
                    failures_total: (total > fails.len()).then_some(total),
                    failures: fails,
                });
            }
        }
        res.contacts = Some(info);
        Ok(res)
    }

    /// Where floating group `base` (with `riders`) should go.
    #[allow(clippy::too_many_arguments)]
    fn floating_fix(
        &self,
        geos: &[Geo],
        names: &[String],
        grounded: &[bool],
        gpos: Option<usize>,
        base: usize,
        riders: &[String],
        tol: f64,
    ) -> FloatingInfo {
        let down = [0.0, -1.0, 0.0];
        let g = &geos[base];
        let mut best: Option<(f64, usize)> = None;
        let mut cands: Vec<(f64, usize)> = Vec::new();
        for (k, o) in geos.iter().enumerate() {
            if !grounded[k] {
                continue;
            }
            let over = (0..3)
                .filter(|&a| a != 1)
                .all(|a| g.bbox.min[a] <= o.bbox.max[a] && o.bbox.min[a] <= g.bbox.max[a]);
            if !over || o.bbox.min[1] > g.bbox.max[1] {
                continue;
            }
            if let Some((t, _)) = drop_first(g, o, down) {
                if t >= 0.0 {
                    cands.push((t, k));
                    if best.is_none_or(|(bt, _)| t < bt) {
                        best = Some((t, k));
                    }
                }
            }
        }
        let plane_gap = (gpos.is_none()).then(|| g.bbox.min[1] as f64);
        let mut f = FloatingInfo {
            object: names[base].clone(),
            ..Default::default()
        };
        let group_cmds = |dy: f64| -> Value {
            let mut cmds = vec![
                json!({"op":"transform","object":names[base],"target":"object","translate":[0.0, r4(-dy as f32), 0.0]}),
            ];
            for r in riders {
                cmds.push(json!({"op":"transform","object":r,"target":"object","translate":[0.0, r4(-dy as f32), 0.0]}));
            }
            if cmds.len() == 1 {
                cmds.remove(0)
            } else {
                Value::Array(cmds)
            }
        };
        match (best, plane_gap) {
            (Some((t, _)), Some(pg)) if pg <= t => {
                f.gap = Some(pg as f32);
                f.below = Some("y=0".into());
                f.fix = Some(group_cmds(pg));
            }
            (Some((t, k)), _) => {
                f.gap = Some(t as f32);
                f.below = Some(names[k].clone());
                // Nothing floats with full contact, unless that would bury
                // the base by more than half its height (a span over a
                // valley): then rest it on the first touch.
                // Everything it would land on at once (a deck on both banks).
                let ons: Vec<usize> = cands
                    .iter()
                    .filter(|(ct, _)| *ct <= t + tol)
                    .map(|&(_, ck)| ck)
                    .collect();
                let half = 0.5 * (g.bbox.max[1] - g.bbox.min[1]) as f64;
                let full = ons.iter().all(|&ck| {
                    drop_full(g, &geos[ck], down, down).is_some_and(|fd| fd.t - t <= half)
                });
                let on = if ons.len() == 1 {
                    json!(names[k])
                } else {
                    json!(ons.iter().map(|&ck| names[ck].clone()).collect::<Vec<_>>())
                };
                let mut cmd = json!({"op":"place","object":names[base],"on":on});
                if !full {
                    cmd["contact"] = json!("first");
                }
                if !riders.is_empty() {
                    cmd["with"] = json!(riders);
                }
                f.fix = Some(cmd);
            }
            (None, Some(pg)) => {
                f.gap = Some(pg as f32);
                f.below = Some("y=0".into());
                f.fix = Some(group_cmds(pg));
            }
            (None, None) => {
                // Nothing under it: name the nearest grounded object.
                let mut near: Option<(f64, usize)> = None;
                for (k, o) in geos.iter().enumerate() {
                    if grounded[k] {
                        let (dd, _, _) = closest(g, o, near.map_or(f64::INFINITY, |x| x.0));
                        if near.is_none_or(|(bd, _)| dd < bd) {
                            near = Some((dd, k));
                        }
                    }
                }
                f.below = near.map(|(_, k)| names[k].clone());
            }
        }
        f
    }
}

/// 4 significant decimals for messages and fixes.
fn r4(x: f32) -> f32 {
    let s = format!("{x:.4}");
    s.parse().unwrap_or(x)
}

fn floating_detail(f: &FloatingInfo) -> String {
    if !f.weak.is_empty() {
        return format!(
            "{} touches {} only at a point or a sliver (under require.min_support): rest it flat on what holds it ({})",
            f.object,
            f.weak.join(", "),
            f.fix.as_ref().map_or("place it".to_string(), |x| x.to_string())
        );
    }
    match (&f.group, f.gap, &f.below) {
        (Some(g), _, _) => format!("{} floats with {g}, which is not on anything", f.object),
        (None, Some(gap), Some(b)) if b == "y=0" && gap < 0.0 => format!(
            "{} is buried under the ground (y = 0): move it up by {} so it stands on it",
            f.object,
            r4(-gap)
        ),
        (None, Some(gap), Some(b)) if b == "y=0" => format!(
            "{} floats {} above the ground (y = 0): move it down by that",
            f.object,
            r4(gap)
        ),
        (None, Some(gap), Some(b)) => {
            format!("{} floats {} above {b}: place it on {b}", f.object, r4(gap))
        }
        (None, _, Some(b)) => format!(
            "{} floats with nothing under it (nearest grounded: {b}): move it over {b}, then place it on {b}",
            f.object
        ),
        _ => format!(
            "{} floats and nothing in the scene stands on the ground: name the terrain with \"ground\"",
            f.object
        ),
    }
}

/// The error when nothing of the targets is under the object.
fn not_over(object: &str, targets: &[String], obj: &Geo, target: &Geo) -> CommandError {
    let c = obj.bbox.center();
    let (lo, hi) = (target.bbox.min, target.bbox.max);
    CommandError::invalid_with(
        "at",
        format!(
            "nothing of '{}' is under '{object}' (its centre is at x {}, z {})",
            targets.join("', '"),
            r4(c[0]),
            r4(c[2])
        ),
        format!(
            "x {}..{}, z {}..{}",
            r4(lo[0]),
            r4(hi[0]),
            r4(lo[2]),
            r4(hi[2])
        ),
        format!(
            "give \"at\":[x,z] over '{}', or move '{object}' there first",
            targets.join("', '")
        ),
    )
}
