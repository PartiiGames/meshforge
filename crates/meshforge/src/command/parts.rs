//! [`Session::part_report`]: the scene cut into connected parts, and what is
//! wrong with them: parts nothing holds (floating), open surfaces, parts
//! wound inside out. The floating test is [`check_contacts`]'s own geometry
//! (`contact_geo`), run on parts instead of objects.
//!
//! [`check_contacts`]: super::Command::CheckContacts

use super::contact_geo::{
    boxes_near, closest, cross, crossing, d3, dot, f3, inside, sub, sunk_point, Geo, V,
};
use super::Session;
use crate::attr::{AttrDomain, MATERIAL};
use crate::math::Point3;
use std::collections::HashMap;

/// Most parts the floating test compares (it looks at every pair).
const MAX_PARTS: usize = 4096;
/// Most pairs of parts looked at to tell a cavity from an inside-out part.
const MAX_CAVITY_PAIRS: usize = 20_000_000;
/// Floating groups whose move is worked out.
const MAX_OFFSETS: usize = 3;

/// One part with a problem.
#[derive(Clone, Debug, PartialEq)]
pub struct PartIssue {
    /// Object the part belongs to.
    pub object: String,
    /// Triangles of the part.
    pub triangles: usize,
    /// Centre of its bounding box.
    pub center: Point3,
    /// Size of its bounding box.
    pub size: Point3,
    /// Open: edges with a face on one side only (or with faces wound
    /// against each other). 0 for the other problems.
    pub edges: usize,
    /// Open: it has no hole, only faces wound against their neighbours.
    pub flipped: bool,
    /// Its faces in the object's mesh (with modifiers: in the result).
    pub faces: Vec<u32>,
}

/// Parts that touch each other, but nothing that stands.
#[derive(Clone, Debug, PartialEq)]
pub struct FloatingGroup {
    /// Its parts, the biggest first.
    pub parts: Vec<PartIssue>,
    /// Objects that are in it as a whole, by name.
    pub whole: Vec<String>,
    /// The move that makes the group touch the nearest held part. `None`
    /// past the third group (each costs a full search).
    pub offset: Option<Point3>,
    /// No face of a part outside the group reaches into the box of one of
    /// its parts in the same object: boxes can select the group.
    pub separable: bool,
}

/// What [`Session::part_report`] found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PartReport {
    /// Connected parts in all (faces joined across shared edges; vertices
    /// at the same position count as one).
    pub parts: usize,
    /// Lowest y of the scene (0 when it is empty).
    pub lowest: f32,
    /// Groups of parts not connected, by touching or overlapping, to one
    /// standing at the lowest level. `None`: too many parts to compare.
    pub floating: Option<Vec<FloatingGroup>>,
    /// Parts with open edges on faces that need a closed surface.
    pub open: Vec<PartIssue>,
    /// Closed parts whose faces point inwards (a cavity inside another
    /// closed part of its object is not one). `None`: too many parts to
    /// compare.
    pub inside_out: Option<Vec<PartIssue>>,
    /// Those cavities. Empty when there are too many parts to compare.
    pub cavities: Vec<PartIssue>,
}

struct Part {
    object: usize,
    geo: Geo,
    open: usize,
    /// Edges with one face only.
    holes: usize,
    faces: Vec<u32>,
}

fn root(p: &mut [u32], mut x: u32) -> u32 {
    while p[x as usize] != x {
        p[x as usize] = p[p[x as usize] as usize];
        x = p[x as usize];
    }
    x
}

fn join(p: &mut [u32], a: u32, b: u32) {
    let (a, b) = (root(p, a), root(p, b));
    p[a.max(b) as usize] = a.min(b);
}

/// The parts of one surface: `tris` over `pos`, `of[t]`: the face triangle
/// `t` is from, and whether it may have open edges (a leaf card).
fn split(
    object: usize,
    pos: &[Point3],
    tris: &[[u32; 3]],
    of: &[(u32, bool)],
    out: &mut Vec<Part>,
) {
    // Weld by position, so seams and cut edges do not count as borders.
    let mut at: HashMap<[u32; 3], u32> = HashMap::with_capacity(pos.len());
    let weld: Vec<u32> = pos
        .iter()
        .enumerate()
        .map(|(i, p)| *at.entry(p.map(|x| (x + 0.0).to_bits())).or_insert(i as u32))
        .collect();
    let keep: Vec<([u32; 3], (u32, bool))> = tris
        .iter()
        .zip(of)
        .filter(|(t, _)| {
            t.iter()
                .all(|&v| pos[v as usize].iter().all(|x| x.is_finite()))
        })
        .map(|(t, &s)| (t.map(|v| weld[v as usize]), s))
        .filter(|(t, _)| t[0] != t[1] && t[1] != t[2] && t[2] != t[0])
        .collect();
    let mut edges: Vec<(u32, u32, i32, u32)> = Vec::with_capacity(keep.len() * 3);
    for (i, (t, _)) in keep.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            edges.push((a.min(b), a.max(b), if a < b { 1 } else { -1 }, i as u32));
        }
    }
    edges.sort_unstable();
    let mut parent: Vec<u32> = (0..keep.len() as u32).collect();
    // (triangle, needs a closed surface, one face only) per unbalanced edge.
    let mut unbalanced: Vec<(u32, bool, bool)> = Vec::new();
    for run in edges.chunk_by(|x, y| (x.0, x.1) == (y.0, y.1)) {
        for e in &run[1..] {
            join(&mut parent, run[0].3, e.3);
        }
        if run.iter().map(|e| e.2).sum::<i32>() != 0 {
            unbalanced.push((
                run[0].3,
                run.iter().any(|e| !keep[e.3 as usize].1 .1),
                run.len() == 1,
            ));
        }
    }
    // Members per root, parts in order of their first triangle.
    let mut slot: Vec<u32> = vec![u32::MAX; keep.len()];
    let mut members: Vec<Vec<u32>> = Vec::new();
    for t in 0..keep.len() as u32 {
        let r = root(&mut parent, t) as usize;
        if slot[r] == u32::MAX {
            slot[r] = members.len() as u32;
            members.push(Vec::new());
        }
        members[slot[r] as usize].push(t);
    }
    let mut border = vec![(0usize, 0usize, 0usize); members.len()];
    for (t, bad, hole) in unbalanced {
        let b = &mut border[slot[root(&mut parent, t) as usize] as usize];
        b.0 += 1;
        b.1 += usize::from(bad);
        b.2 += usize::from(hole);
    }
    let mut local = vec![u32::MAX; pos.len()];
    for (m, (all, bad, holes)) in members.iter().zip(border) {
        let mut p = Vec::new();
        let mut used = Vec::new();
        let ts: Vec<[u32; 3]> = m
            .iter()
            .map(|&t| {
                keep[t as usize].0.map(|v| {
                    let l = &mut local[v as usize];
                    if *l == u32::MAX {
                        *l = p.len() as u32;
                        p.push(pos[v as usize]);
                        used.push(v);
                    }
                    *l
                })
            })
            .collect();
        for v in used {
            local[v as usize] = u32::MAX;
        }
        // The triangles of a face follow each other.
        let mut faces: Vec<u32> = m.iter().map(|&t| keep[t as usize].1 .0).collect();
        faces.dedup();
        if let Some(geo) = Geo::from_parts(p, ts, all == 0) {
            out.push(Part {
                object,
                geo,
                open: bad,
                holes,
                faces,
            });
        }
    }
}

/// Six times the signed volume about the part's own centre.
fn volume6(g: &Geo) -> f64 {
    let (lo, hi) = (d3(g.bbox.min), d3(g.bbox.max));
    let c: V = std::array::from_fn(|k| 0.5 * (lo[k] + hi[k]));
    g.triangles()
        .map(|t| {
            let [a, b, d] = t.map(|p| sub(p, c));
            dot(a, cross(b, d))
        })
        .sum()
}

impl Session {
    /// Cuts every visible mesh object (as exported: modifiers applied, bind
    /// pose) into connected parts and lists the floating, open and
    /// inside-out ones. Parts closer than `tolerance` touch. `open_ok(k)`:
    /// faces of session material `k` (`None`: no material) may have open
    /// edges, e.g. double-sided leaf cards.
    pub fn part_report(
        &self,
        tolerance: f32,
        open_ok: &dyn Fn(Option<usize>) -> bool,
    ) -> PartReport {
        let mut parts: Vec<Part> = Vec::new();
        for (i, o) in self.objects.iter().enumerate() {
            if o.hidden || o.placeless().is_some() {
                continue;
            }
            // A scatter set is all its copies.
            let m = match o.world_mesh("part_report", u64::MAX) {
                Ok(m) if o.shared().is_some() => std::sync::Arc::new(m.into_owned()),
                _ => o.evaluated(),
            };
            let layer = m.attr(AttrDomain::Face, MATERIAL).and_then(|a| a.as_i32());
            let ht = m.triangulate();
            let tris: Vec<[u32; 3]> = ht
                .iter()
                .map(|t| t.map(|h| m.from_vertex(h).raw()))
                .collect();
            let of: Vec<(u32, bool)> = ht
                .iter()
                .map(|t| {
                    let f = m.face(t[0]);
                    let ok = open_ok(
                        f.and_then(|f| layer?.get(f.index()).copied())
                            .and_then(|k| usize::try_from(k).ok()),
                    );
                    (f.map_or(u32::MAX, |f| f.raw()), ok)
                })
                .collect();
            split(i, m.positions(), &tris, &of, &mut parts);
        }
        let issue = |p: &Part, edges: usize| {
            let b = &p.geo.bbox;
            PartIssue {
                object: self.objects[p.object].name.clone(),
                triangles: p.geo.triangles().count(),
                center: b.center(),
                size: b.size(),
                edges,
                flipped: edges > 0 && p.holes == 0,
                faces: p.faces.clone(),
            }
        };
        let lowest = parts
            .iter()
            .map(|p| p.geo.bbox.min[1])
            .fold(f32::INFINITY, f32::min);
        let mut out = PartReport {
            parts: parts.len(),
            lowest: if lowest.is_finite() { lowest } else { 0.0 },
            ..Default::default()
        };
        out.open = parts
            .iter()
            .filter(|p| p.open > 0)
            .map(|p| issue(p, p.open))
            .collect();
        let list = |v: Vec<usize>| -> Vec<PartIssue> {
            v.into_iter().map(|i| issue(&parts[i], 0)).collect()
        };
        if let Some((turned, cavities)) = inside_out(&parts) {
            out.inside_out = Some(list(turned));
            out.cavities = list(cavities);
        }
        if parts.len() <= MAX_PARTS {
            let groups = floating(&parts, tolerance, lowest);
            out.floating = Some(
                groups
                    .into_iter()
                    .map(|(g, offset)| {
                        let (whole, separable) = outline(&parts, &g);
                        FloatingGroup {
                            parts: g.iter().map(|&i| issue(&parts[i], 0)).collect(),
                            whole: whole
                                .into_iter()
                                .map(|o| self.objects[o].name.clone())
                                .collect(),
                            offset: offset.map(f3),
                            separable,
                        }
                    })
                    .collect(),
            );
        }
        out
    }
}

/// Closed parts wound inwards that are not a cavity of a bigger part of
/// their object, and those that are. `None`: too many to compare.
fn inside_out(parts: &[Part]) -> Option<(Vec<usize>, Vec<usize>)> {
    let volume: Vec<f64> = parts
        .iter()
        .map(|p| if p.geo.closed { volume6(&p.geo) } else { 0.0 })
        .collect();
    // What can hold a cavity, per object, the biggest first.
    let mut solid: Vec<usize> = (0..parts.len()).filter(|&i| volume[i] > 0.0).collect();
    solid.sort_by(|&a, &b| {
        let size = |i: usize| parts[i].geo.diag();
        (parts[a].object, size(b))
            .partial_cmp(&(parts[b].object, size(a)))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut pairs = 0;
    let (mut out, mut cavities) = (Vec::new(), Vec::new());
    for (i, p) in parts.iter().enumerate() {
        let d = p.geo.diag();
        if !p.geo.closed || volume[i] >= -1e-7 * d * d * d {
            continue;
        }
        let from = solid.partition_point(|&q| parts[q].object < p.object);
        let mut cavity = false;
        for &q in &solid[from..] {
            let q = &parts[q];
            if q.object != p.object || q.geo.diag() < d {
                break;
            }
            pairs += 1;
            if pairs > MAX_CAVITY_PAIRS {
                return None;
            }
            let (a, b) = (&p.geo.bbox, &q.geo.bbox);
            if (0..3).all(|k| b.min[k] <= a.min[k] && a.max[k] <= b.max[k]) {
                // Each point costs a ray through `q`.
                pairs += p.geo.points().count();
                if p.geo.points().all(|x| inside(&q.geo, x)) {
                    cavity = true;
                    break;
                }
            }
        }
        if cavity {
            cavities.push(i);
        } else {
            out.push(i);
        }
    }
    Some((out, cavities))
}

/// The objects wholly in group `g`, and whether boxes around its parts hold
/// no triangle of another part of the same object (a face centre in a box
/// would be selected with it).
fn outline(parts: &[Part], g: &[usize]) -> (Vec<usize>, bool) {
    let mut mine = vec![false; parts.len()];
    g.iter().for_each(|&i| mine[i] = true);
    let mut objects: Vec<usize> = g.iter().map(|&i| parts[i].object).collect();
    objects.sort_unstable();
    objects.dedup();
    let rest = |o: usize| (0..parts.len()).filter(move |&i| parts[i].object == o);
    let whole: Vec<usize> = objects
        .iter()
        .copied()
        .filter(|&o| rest(o).all(|i| mine[i]))
        .collect();
    let separable = g
        .iter()
        .filter(|&&i| !whole.contains(&parts[i].object))
        .all(|&i| {
            let b = &parts[i].geo.bbox;
            rest(parts[i].object).filter(|&j| !mine[j]).all(|j| {
                !boxes_near(b, &parts[j].geo.bbox, 0.002)
                    || parts[j].geo.triangles().all(|t| {
                        (0..3).any(|k| {
                            let at = |i: usize| t[i][k];
                            let lo = at(0).min(at(1)).min(at(2));
                            let hi = at(0).max(at(1)).max(at(2));
                            hi < f64::from(b.min[k]) - 0.002 || lo > f64::from(b.max[k]) + 0.002
                        })
                    })
            })
        });
    (whole, separable)
}

/// Groups of parts not connected to one standing at `lowest`, each group's
/// biggest part first; for the first few the move that closes the gap to
/// the nearest held part.
fn floating(parts: &[Part], tol: f32, lowest: f32) -> Vec<(Vec<usize>, Option<V>)> {
    let n = parts.len();
    let t = f64::from(tol);
    let mut group: Vec<u32> = (0..n as u32).collect();
    let stands: Vec<usize> = (0..n)
        .filter(|&i| parts[i].geo.bbox.min[1] <= lowest + tol)
        .collect();
    for w in stands.windows(2) {
        join(&mut group, w[0] as u32, w[1] as u32);
    }
    for i in 0..n {
        for j in i + 1..n {
            let (a, b) = (&parts[i].geo, &parts[j].geo);
            if !boxes_near(&a.bbox, &b.bbox, tol)
                || root(&mut group, i as u32) == root(&mut group, j as u32)
            {
                continue;
            }
            if closest(a, b, t * 1.0001).0 < t
                || crossing(a, b, t).is_some()
                || sunk_point(a, b, t).is_some()
                || sunk_point(b, a, t).is_some()
            {
                join(&mut group, i as u32, j as u32);
            }
        }
    }
    let Some(&first) = stands.first() else {
        return Vec::new();
    };
    let held = root(&mut group, first as u32);
    let roots: Vec<u32> = (0..n as u32).map(|i| root(&mut group, i)).collect();
    let mut seen: Vec<u32> = Vec::new();
    let mut out = Vec::new();
    for i in 0..n {
        let r = roots[i];
        if r == held || seen.contains(&r) {
            continue;
        }
        seen.push(r);
        let mut g: Vec<usize> = (i..n).filter(|&k| roots[k] == r).collect();
        g.sort_by(|&a, &b| parts[b].geo.diag().total_cmp(&parts[a].geo.diag()));
        let offset = (seen.len() <= MAX_OFFSETS).then(|| {
            let mut best = (f64::INFINITY, [0.0; 3]);
            for &k in &g {
                for h in (0..n).filter(|&h| roots[h] == held) {
                    let (d, pa, pb) = closest(&parts[k].geo, &parts[h].geo, best.0);
                    if d < best.0 {
                        best = (d, sub(pb, pa));
                    }
                }
            }
            best.1
        });
        out.push((g, offset));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn session(cmds: Value) -> Session {
        let mut s = Session::new();
        let r: Value = serde_json::from_str(&s.apply_json(&cmds.to_string())).unwrap();
        assert_eq!(r["ok"], true, "{r}");
        s
    }

    fn report(cmds: Value) -> PartReport {
        session(cmds).part_report(0.002, &|_| false)
    }

    fn cube(name: &str, size: [f32; 3], c: [f32; 3]) -> Value {
        json!({"op":"create_primitive","kind":"cube","name":name,"size":size,"center":c})
    }

    #[test]
    fn touching_overlapping_and_floating_parts() {
        // Touching, overlapping, and a part held only through another.
        let r = report(json!([
            cube("a", [1.0; 3], [0.0, 0.5, 0.0]),
            cube("b", [0.5; 3], [0.0, 1.25, 0.0]),
            cube("c", [0.5; 3], [0.0, 1.6, 0.0]),
        ]));
        assert_eq!((r.parts, r.lowest), (3, 0.0));
        assert_eq!(r.floating, Some(vec![]));
        assert!(r.open.is_empty() && r.inside_out == Some(vec![]), "{r:?}");
        // 0.2 above the box: floats, and the offset closes the gap. The
        // whole scene off the ground changes nothing.
        let r = report(json!([
            cube("a", [1.0; 3], [0.0, 5.5, 0.0]),
            cube("b", [0.5; 3], [0.0, 6.45, 0.0]),
        ]));
        assert_eq!(r.lowest, 5.0);
        let f = r.floating.unwrap();
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(
            (f[0].parts.len(), &f[0].whole[..]),
            (1, &["b".to_string()][..])
        );
        let offset = f[0].offset.unwrap();
        assert!(
            (offset[1] + 0.2).abs() < 1e-5 && offset[0].abs() < 1e-5,
            "{f:?}"
        );
        // Two parts side by side both stand: neither floats. A part joined
        // into one object is still its own part.
        let r = report(json!([
            cube("a", [1.0; 3], [0.0, 0.5, 0.0]),
            cube("b", [1.0; 3], [3.0, 0.5, 0.0]),
            cube("c", [0.2; 3], [0.0, 2.0, 0.0]),
            {"op":"join","objects":["a","c"]},
        ]));
        assert_eq!(r.parts, 3);
        let f = r.floating.unwrap();
        assert_eq!((f.len(), f[0].parts[0].object.as_str()), (1, "a"), "{f:?}");
        assert!(f[0].whole.is_empty() && f[0].separable, "{f:?}");
    }

    #[test]
    fn floating_parts_that_touch_are_one_group() {
        let r = report(json!([
            cube("a", [1.0; 3], [0.0, 0.5, 0.0]),
            cube("b", [0.5; 3], [0.0, 2.0, 0.0]),
            cube("c", [0.2; 3], [0.0, 2.35, 0.0]),
        ]));
        let f = r.floating.unwrap();
        assert_eq!((f.len(), f[0].parts.len(), f[0].whole.len()), (1, 2, 2));
        assert_eq!(f[0].parts[0].object, "b");
        // Twelve apart: twelve groups, and a move for the first three.
        let mut c = vec![cube("a", [1.0; 3], [0.0, 0.5, 0.0])];
        for i in 0..12 {
            c.push(cube(&format!("b{i}"), [0.5; 3], [i as f32, 3.0, 0.0]));
        }
        let f = report(json!(c)).floating.unwrap();
        assert_eq!(f.len(), 12);
        assert_eq!(f.iter().filter(|g| g.offset.is_some()).count(), 3);
        // A held part inside the floating one's box.
        let r = report(json!([
            cube("a", [1.0; 3], [0.0, 0.5, 0.0]),
            {"op":"create_primitive","kind":"torus","name":"ring","radius":2.0,"minor_radius":0.1,"center":[0,0.5,0]},
            {"op":"join","objects":["a","ring"]},
        ]));
        let f = r.floating.unwrap();
        assert!(f.len() == 1 && !f[0].separable, "{f:?}");
    }

    /// Sixteen thousand boxes, half of them wound inwards.
    #[test]
    fn many_inside_out_parts_stay_quick() {
        let r = report(json!([
            cube("a", [0.5; 3], [0.0, 0.25, 0.0]),
            cube("b", [0.4; 3], [0.0, 0.25, 40.0]),
            {"op":"flip_normals","object":"b","target":"object"},
            {"op":"join","objects":["a","b"]},
            {"op":"array","object":"a","count":100,"offset":[1,0,0],"count2":80,"offset2":[0,1,0]},
        ]));
        assert_eq!(r.parts, 16000);
        assert!(r.floating.is_none());
        assert!(r.inside_out.is_none_or(|v| v.len() == 8000));
    }

    #[test]
    fn open_and_inside_out_parts() {
        let cmds = json!([
            cube("a", [1.0; 3], [0.0, 0.5, 0.0]),
            {"op":"select","object":"a","select":{"faces_facing":[0,1,0]}},
            {"op":"delete_faces","object":"a"},
        ]);
        let r = report(cmds.clone());
        assert_eq!(r.open.len(), 1);
        assert_eq!((r.open[0].edges, r.open[0].flipped), (4, false));
        assert!(session(cmds).part_report(0.002, &|_| true).open.is_empty());
        let flip = json!({"op":"flip_normals","object":"b","target":"object"});
        let r = report(json!([cube("b", [0.4; 3], [0.0, 0.2, 0.0]), flip]));
        assert_eq!(r.inside_out.as_ref().map(Vec::len), Some(1), "{r:?}");
        assert!(r.open.is_empty());
        // One face turned round: no hole.
        let r = report(json!([
            cube("b", [0.4; 3], [0.0, 0.2, 0.0]),
            {"op":"select","object":"b","select":{"faces_facing":[0,1,0]}},
            {"op":"flip_normals","object":"b","target":"selection"},
        ]));
        assert!(r.open.len() == 1 && r.open[0].flipped, "{r:?}");
        // The same flipped box as a cavity of one object: fine.
        let r = report(json!([
            cube("b", [0.4; 3], [0.0, 0.5, 0.0]), flip,
            cube("a", [1.0; 3], [0.0, 0.5, 0.0]),
            {"op":"join","objects":["a","b"]},
        ]));
        assert!(r.inside_out == Some(vec![]) && r.parts == 2, "{r:?}");
        // Empty scene.
        assert_eq!(report(json!([])).parts, 0);
    }
}
