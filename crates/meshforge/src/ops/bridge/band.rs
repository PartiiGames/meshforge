//! The general band: open chains, curved and bulged bands, cuts between
//! chains of different lengths, and merging instead of a band.

use super::{BridgeCurve, BridgeError, BridgeOptions, BridgeResult, MAX_BRIDGE_CUTS};
use crate::handles::{EdgeId, FaceId, HalfEdgeId, VertId};
use crate::mesh::{Mesh, NONE};
use crate::ops::fill_loops::{inherit_face_layers, CornerSources};
use crate::ops::rewind::Rewind;
use crate::ops::util::{blend_weights, lerp_layers, lerp_value};
use std::collections::HashMap;

type V = [f64; 3];

fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn axpy(a: V, s: f64, b: V) -> V {
    [a[0] + s * b[0], a[1] + s * b[1], a[2] + s * b[2]]
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn len(a: V) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: V) -> V {
    let l = len(a);
    if l > 1e-30 {
        a.map(|x| x / l)
    } else {
        [0.0; 3]
    }
}
fn pos(m: &Mesh, v: u32) -> V {
    m.pos[v as usize].map(|x| x as f64)
}

/// Consecutive boundary half-edges (the next one of each is the one after
/// it), at least one, not a whole loop.
fn check_chain(mesh: &Mesh, c: &[HalfEdgeId]) -> Result<(), BridgeError> {
    if c.is_empty() {
        return Err(BridgeError::NotBoundary);
    }
    for (i, &h) in c.iter().enumerate() {
        if !mesh.is_halfedge_alive(h) || !mesh.is_boundary_halfedge(h) {
            return Err(BridgeError::NotBoundary);
        }
        if i > 0 && mesh.next(c[i - 1]) != h {
            return Err(BridgeError::Chain);
        }
    }
    if mesh.next(c[c.len() - 1]) == c[0] {
        return Err(BridgeError::Chain);
    }
    Ok(())
}

/// Joins two open chains of boundary edges with a band of faces: `a` and
/// `b` are runs of consecutive boundary half-edges sharing no vertex; they
/// may lie on the same boundary loop. The band runs from one chain's start
/// to the other's end, as the faces beside them demand. Equal chains are
/// paired in order, others by their arc length. `opts.twist` is ignored.
pub fn bridge_chains(
    mesh: &mut Mesh,
    a: &[HalfEdgeId],
    b: &[HalfEdgeId],
    opts: &BridgeOptions,
) -> Result<BridgeResult, BridgeError> {
    check_chain(mesh, a)?;
    check_chain(mesh, b)?;
    let verts = |c: &[HalfEdgeId]| -> Vec<u32> {
        let mut v: Vec<u32> = c.iter().map(|&h| mesh.from_vertex(h).0).collect();
        v.push(mesh.to_vertex(c[c.len() - 1]).0);
        v
    };
    let la = verts(a);
    let mut lb = verts(b);
    lb.reverse();
    let mut all: Vec<u32> = la.iter().chain(&lb).copied().collect();
    all.sort_unstable();
    if all.windows(2).any(|w| w[0] == w[1]) {
        return Err(BridgeError::Topology);
    }
    if opts.cuts > MAX_BRIDGE_CUTS {
        return Err(BridgeError::Cuts);
    }
    opts.check()?;
    if let Some(at) = opts.merge {
        return merge(mesh, &la, &lb, at);
    }
    let pairs = if la.len() == lb.len() {
        (0..la.len()).map(|i| (i, i)).collect()
    } else {
        zip(mesh, &la, &lb, false)
    };
    band(mesh, &la, &lb, &pairs, false, opts)
}

/// Pairs of different chains by normalised arc length: from (0, 0) each
/// step moves on along one of them. `closed` lists run back to the start
/// (the last pair then is `(na, nb)`).
pub(super) fn zip(mesh: &Mesh, la: &[u32], lb: &[u32], closed: bool) -> Vec<(usize, usize)> {
    let arc = |l: &[u32]| -> Vec<f64> {
        let n = if closed { l.len() } else { l.len() - 1 };
        let mut acc = vec![0.0];
        let mut s = 0.0;
        for i in 0..n {
            s += len(sub(pos(mesh, l[(i + 1) % l.len()]), pos(mesh, l[i])));
            acc.push(s);
        }
        let tot = s.max(1e-30);
        acc.iter().map(|x| x / tot).collect()
    };
    let (ta, tb) = (arc(la), arc(lb));
    let (na, nb) = (ta.len() - 1, tb.len() - 1);
    let (mut i, mut j) = (0, 0);
    let mut out = vec![(0, 0)];
    while i < na || j < nb {
        if j >= nb || (i < na && ta[i + 1] <= tb[j + 1]) {
            i += 1;
        } else {
            j += 1;
        }
        out.push((i, j));
    }
    out
}

/// Which way the surface goes on from each vertex of a chain of boundary
/// edges, in the plane of the faces beside it.
fn tangents(mesh: &Mesh, l: &[u32], closed: bool) -> Vec<V> {
    let n = l.len();
    // One normal per face, however many of its edges the chain has.
    let mut normals: HashMap<u32, V> = HashMap::new();
    let mut edge = |i: usize, j: usize| -> V {
        let (u, w) = (VertId(l[i]), VertId(l[j]));
        let Some(h) = mesh.find_halfedge(u, w) else {
            return [0.0; 3];
        };
        let h = if mesh.he[h.index()].face == NONE {
            h.twin()
        } else {
            h
        };
        let f = mesh.he[h.index()].face;
        if f == NONE {
            return [0.0; 3];
        }
        let d = sub(
            pos(mesh, mesh.to_vertex(h).0),
            pos(mesh, mesh.from_vertex(h).0),
        );
        let n = *normals
            .entry(f)
            .or_insert_with(|| mesh.face_newell(FaceId(f)).map(|x| x as f64));
        unit(cross(d, n))
    };
    (0..n)
        .map(|i| {
            let mut t = [0.0; 3];
            if closed || i > 0 {
                t = axpy(t, 1.0, edge((i + n - 1) % n, i));
            }
            if closed || i + 1 < n {
                t = axpy(t, 1.0, edge(i, (i + 1) % n));
            }
            unit(t)
        })
        .collect()
}

/// The direction a whole loop opens in: the normal of its plane (or, open
/// chains, the mean direction the surface goes on in), away from the
/// surface or, if that says nothing, towards the other loop.
fn opening(mesh: &Mesh, l: &[u32], t: &[V], closed: bool, to_other: V) -> V {
    let mean = t
        .iter()
        .fold([0.0; 3], |a, &x| axpy(a, 1.0 / t.len() as f64, x));
    if !closed {
        return if len(mean) > 0.1 {
            unit(mean)
        } else {
            unit(to_other)
        };
    }
    let o = pos(mesh, l[0]);
    let mut n = [0.0; 3];
    for i in 0..l.len() {
        let c = cross(
            sub(pos(mesh, l[i]), o),
            sub(pos(mesh, l[(i + 1) % l.len()]), o),
        );
        n = axpy(n, 1.0, c);
    }
    let n = unit(n);
    let s = if dot(mean, n).abs() > 0.1 {
        dot(mean, n)
    } else {
        dot(to_other, n)
    };
    if s < 0.0 {
        n.map(|x| -x)
    } else {
        n
    }
}

/// Handle length of the cubic that starts along `da` and ends along `db`,
/// as a share of the chord: a circular arc's where one fits.
fn handle(da: V, db: V) -> f64 {
    let c = dot(da, db).clamp(-1.0, 1.0);
    let turn = libm::acos(c);
    if turn < 1e-4 {
        return 1.0 / 3.0;
    }
    2.0 / 3.0 * libm::tan(turn * 0.25) / libm::sin(turn * 0.5)
}

/// Builds the band over `pairs` of `la` and `lb` (which run the same way,
/// `la` as its boundary does). Closed bands join the last pair to the
/// first, unless that is the pair past the end from [`zip`].
pub(super) fn band(
    mesh: &mut Mesh,
    la: &[u32],
    lb: &[u32],
    pairs: &[(usize, usize)],
    closed: bool,
    opts: &BridgeOptions,
) -> Result<BridgeResult, BridgeError> {
    let k = opts.cuts as usize;
    let mut pairs = pairs.to_vec();
    if closed && pairs[pairs.len() - 1] == (la.len(), lb.len()) {
        pairs.pop();
    }
    let np = pairs.len();
    let at = |p: (usize, usize)| (la[p.0 % la.len()], lb[p.1 % lb.len()]);
    let steps = if closed { np } else { np - 1 };
    mesh.reserve_grow(np * k, np * (2 * k + 1), steps * (k + 1));
    let before = Rewind::new(mesh, &[la, lb].concat(), &[]);
    let old_faces = mesh.f_he.len();
    // Corner sources: every boundary half-edge of both chains, and the ones
    // that go on from an open chain (its last vertex starts no edge of it).
    let mut hs: Vec<HalfEdgeId> = Vec::new();
    if !mesh.cattrs.layers.is_empty() {
        for l in [la, lb] {
            for i in 0..if closed { l.len() } else { l.len() - 1 } {
                let (u, w) = (VertId(l[i]), VertId(l[(i + 1) % l.len()]));
                let Some(h) = mesh.find_halfedge(u, w) else {
                    continue;
                };
                let h = if mesh.is_boundary_halfedge(h) {
                    h
                } else {
                    h.twin()
                };
                hs.push(h);
                if !closed {
                    hs.push(mesh.next(h));
                }
            }
        }
    }
    let corners = CornerSources::from_edges(mesh, hs);
    // Positions of the cut rings.
    let mut rings: Vec<Vec<V>> = Vec::with_capacity(k);
    if k > 0 {
        let mean = |l: &[u32]| {
            l.iter().fold([0.0; 3], |a, &v| {
                axpy(a, 1.0 / l.len() as f64, pos(mesh, v))
            })
        };
        let dirs: Option<(Vec<V>, Vec<V>)> = match opts.curve {
            BridgeCurve::Linear => None,
            curve => {
                let (ta, tb) = (tangents(mesh, la, closed), tangents(mesh, lb, closed));
                Some(if curve == BridgeCurve::Surface {
                    (ta, tb)
                } else {
                    let d = sub(mean(lb), mean(la));
                    let da = opening(mesh, la, &ta, closed, d);
                    let db = opening(mesh, lb, &tb, closed, d.map(|x| -x));
                    (vec![da; la.len()], vec![db; lb.len()])
                })
            }
        };
        for c in 1..=k {
            let t = c as f64 / (k + 1) as f64;
            let mut ring: Vec<V> = pairs
                .iter()
                .map(|&p| {
                    let (u, w) = at(p);
                    let (u, w) = (pos(mesh, u), pos(mesh, w));
                    let Some((da, db)) = &dirs else {
                        return axpy(u, t, sub(w, u));
                    };
                    let (da, db) = (da[p.0 % la.len()], db[p.1 % lb.len()].map(|x| -x));
                    let h = handle(da, db) * len(sub(w, u)) * opts.smoothness as f64;
                    let (x, y) = (axpy(u, h, da), axpy(w, -h, db));
                    let s = 1.0 - t;
                    let b = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
                    std::array::from_fn(|i| b[0] * u[i] + b[1] * x[i] + b[2] * y[i] + b[3] * w[i])
                })
                .collect();
            if opts.profile != 0.0 {
                let tent = 1.0 - (2.0 * t - 1.0).abs();
                let s = 1.0 + opts.profile as f64 * opts.profile_shape.at(tent as f32) as f64;
                let c = ring
                    .iter()
                    .fold([0.0; 3], |a, &x| axpy(a, 1.0 / np as f64, x));
                for x in &mut ring {
                    *x = axpy(c, s, sub(*x, c));
                }
            }
            rings.push(ring);
        }
    }
    let mut res = BridgeResult::default();
    // The band's vertices, `ids[r][p]`.
    let mut ids: Vec<Vec<u32>> = vec![pairs.iter().map(|&p| at(p).0).collect()];
    for (c, ring) in rings.iter().enumerate() {
        let t = (c + 1) as f32 / (k + 1) as f32;
        let row = pairs
            .iter()
            .zip(ring)
            .map(|(&p, q)| {
                let (u, w) = at(p);
                let m = mesh.add_vertex(q.map(|x| x as f32)).0;
                lerp_layers(&mut mesh.vattrs, u as usize, w as usize, t, m as usize);
                if let Some(sw) = &mut mesh.weights {
                    let (buf, n) = blend_weights(sw, &[(u, 1.0 - t), (w, t)]);
                    sw.set(m as usize, &buf[..n as usize]).expect("valid blend");
                }
                res.new_vertices.push(VertId(m));
                m
            })
            .collect();
        ids.push(row);
    }
    ids.push(pairs.iter().map(|&p| at(p).1).collect());
    let mut ok = true;
    'faces: for r in 0..=k {
        for p in 0..steps {
            let q = (p + 1) % np;
            let mut f = vec![VertId(ids[r][p])];
            for v in [ids[r][q], ids[r + 1][q], ids[r + 1][p]] {
                let v = VertId(v);
                if v != f[f.len() - 1] && v != f[0] {
                    f.push(v);
                }
            }
            let Ok(f) = mesh.add_face(&f) else {
                ok = false;
                break 'faces;
            };
            inherit_face_layers(mesh, f);
            corners.apply(mesh, f);
            res.faces.push(f);
        }
    }
    if !ok {
        before.undo(mesh);
        return Err(BridgeError::Topology);
    }
    // Face layers of the inner rows come from the A side, row by row (the
    // row before was there first); their corners run along the columns.
    if k > 0 {
        let row = |r: usize, p: usize| res.faces[r * steps + p];
        for p in 0..steps {
            let first = row(0, p);
            for r in 1..=k {
                for (_, d) in &mut mesh.fattrs.layers {
                    d.copy_value(first.index(), row(r, p).index());
                }
            }
        }
        if !mesh.cattrs.layers.is_empty() {
            let corner = |mesh: &Mesh, f: FaceId, v: u32| -> usize {
                mesh.face_halfedges(f)
                    .find(|&h| mesh.from_vertex(h).0 == v)
                    .expect("a corner of a band face")
                    .index()
            };
            for p in 0..steps {
                for q in [p, (p + 1) % np] {
                    let a = corner(mesh, row(0, p), ids[0][q]);
                    let b = corner(mesh, row(k, p), ids[k + 1][q]);
                    for c in 1..=k {
                        let t = c as f32 / (k + 1) as f32;
                        for f in [row(c - 1, p), row(c, p)] {
                            let h = corner(mesh, f, ids[c][q]);
                            for (_, d) in &mut mesh.cattrs.layers {
                                lerp_value(d, a, b, t, h);
                            }
                        }
                    }
                }
            }
        }
    }
    debug_assert!(res.faces.iter().all(|f| f.index() >= old_faces));
    Ok(res)
}

/// Welds `lb[i]` to `la[i]` at fraction `at` of the way.
pub(super) fn merge(
    mesh: &mut Mesh,
    la: &[u32],
    lb: &[u32],
    at: f32,
) -> Result<BridgeResult, BridgeError> {
    if la.len() != lb.len() {
        return Err(BridgeError::MergeCounts(la.len(), lb.len()));
    }
    let mut to: Vec<(u32, u32)> = lb.iter().copied().zip(la.iter().copied()).collect();
    to.sort_unstable();
    let map = |v: u32| to.binary_search_by_key(&v, |x| x.0).map_or(v, |i| to[i].1);
    // The faces at B, to be put on A's vertices.
    let mut fs: Vec<u32> = lb
        .iter()
        .flat_map(|&v| mesh.vertex_faces(VertId(v)))
        .map(|f| f.0)
        .collect();
    fs.sort_unstable();
    fs.dedup();
    struct Old {
        f: u32,
        vs: Vec<VertId>,
        hs: Vec<HalfEdgeId>,
    }
    let old: Vec<Old> = fs
        .iter()
        .map(|&f| {
            let hs: Vec<HalfEdgeId> = mesh.face_halfedges(FaceId(f)).collect();
            let vs = hs.iter().map(|&h| mesh.from_vertex(h)).collect();
            Old { f, vs, hs }
        })
        .collect();
    // A face spanning both chains would fold up.
    let mut seen: Vec<u32> = Vec::new();
    for o in &old {
        seen.clear();
        seen.extend(o.vs.iter().map(|v| map(v.0)));
        seen.sort_unstable();
        if seen.windows(2).any(|w| w[0] == w[1]) {
            return Err(BridgeError::Topology);
        }
    }
    let mut flags: Vec<(u32, u32, bool, bool)> = Vec::new();
    if mesh.has_seams() || mesh.has_sharp() {
        for o in &old {
            for &h in &o.hs {
                let e: EdgeId = h.edge();
                let (seam, sharp) = (mesh.is_seam(e), mesh.is_sharp(e));
                if seam || sharp {
                    flags.push((mesh.from_vertex(h).0, mesh.to_vertex(h).0, seam, sharp));
                }
            }
        }
    }
    let mut verts: Vec<u32> = old.iter().flat_map(|o| &o.vs).map(|v| v.0).collect();
    verts.extend(la);
    verts.sort_unstable();
    verts.dedup();
    let fs: Vec<FaceId> = fs.into_iter().map(FaceId).collect();
    let before = Rewind::new(mesh, &verts, &fs);
    // Corner values are read back from the old slots, which deleting leaves
    // as they are and only new faces past the end write over.
    for &f in &fs {
        mesh.delete_face(f, false).expect("a live face");
    }
    for o in &old {
        let vs: Vec<VertId> = o.vs.iter().map(|v| VertId(map(v.0))).collect();
        let Ok(f) = mesh.add_face(&vs) else {
            before.undo(mesh);
            return Err(BridgeError::Topology);
        };
        for (_, d) in &mut mesh.fattrs.layers {
            d.copy_value(o.f as usize, f.index());
        }
        let hs: Vec<HalfEdgeId> = mesh.face_halfedges(f).collect();
        for (h, s) in hs.into_iter().zip(&o.hs) {
            if h != *s {
                for (_, d) in &mut mesh.cattrs.layers {
                    d.copy_value(s.index(), h.index());
                }
            }
        }
    }
    for &(u, w, seam, sharp) in &flags {
        if let Some(h) = mesh.find_halfedge(VertId(map(u)), VertId(map(w))) {
            if seam {
                mesh.set_seam(h.edge(), true);
            }
            if sharp {
                mesh.set_sharp(h.edge(), true);
            }
        }
    }
    for (&a, &b) in la.iter().zip(lb) {
        let (p, q) = (pos(mesh, a), pos(mesh, b));
        mesh.pos[a as usize] = axpy(p, at as f64, sub(q, p)).map(|x| x as f32);
        lerp_layers(&mut mesh.vattrs, a as usize, b as usize, at, a as usize);
        if let Some(sw) = &mut mesh.weights {
            let (buf, n) = blend_weights(sw, &[(a, 1.0 - at), (b, at)]);
            sw.set(a as usize, &buf[..n as usize]).expect("valid blend");
        }
        mesh.delete_isolated_vertex(VertId(b))
            .expect("its faces moved to the other chain");
    }
    Ok(BridgeResult {
        merged: la.len(),
        ..Default::default()
    })
}
