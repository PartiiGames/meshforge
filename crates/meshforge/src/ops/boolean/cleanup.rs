//! Sliver clean-up after a boolean.
//!
//! The arrangement is exact, but the result is rounded to float32 at the
//! end, so two distinct exact points can land on (almost) the same float
//! position: a zero-length edge, and the triangles on it become zero-area
//! needles. A vertex can also land (almost) on the opposite edge of a
//! triangle: a zero-area cap. `validate` flags both. This pass removes them
//! while keeping the mesh closed and manifold:
//!
//! 1. **Collapse** every edge shorter than `1.5e-6 × diag` (the bounding-box
//!    diagonal; `validate` flags `<= 1e-6 × diag`) whose collapse keeps the
//!    surface manifold (the link condition): its endpoints weld into one
//!    vertex (unconnected close vertices never weld, so touching solids
//!    stay apart). Faces that drop below three corners disappear.
//!    Then the shortest edge (up to `100 × tol`) of a zero-area triangle
//!    too small to flip (a micro-triangle a few tolerances across) is
//!    collapsed the same way.
//! 2. **Flip caps**: a triangle whose corner `c` lies within `1.5e-6 ×
//!    diag` of the line through its longest edge `ab` (validate's zero-area
//!    faces are such caps) is removed and `c` is
//!    inserted into the face across `ab`, which is re-triangulated as a fan
//!    from `c` (for a triangle neighbour this is the classic edge flip). No
//!    vertex moves.
//!
//! 3. **Drop films**: a closed shell that still holds a degenerate element
//!    and is thinner than the tolerance on average (`|volume| <= area ×
//!    tol / 2`) is removed: what is left where two solids only touch.
//!
//! Vertices move by at most the collapse length, so the volume changes by
//! less than `area × 1.5e-6 × diag`. The result is only used if it rebuilds
//! cleanly (nothing cut or split), validates, is still closed, and has fewer
//! degenerate elements than before; otherwise the boolean's own output is
//! kept unchanged.

use crate::attr::AttrLayers;
use crate::math::{length, sub, Point3};
use crate::mesh::{Mesh, DEAD, NONE};
use std::collections::HashMap;

/// What the clean-up did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CleanupStats {
    /// Vertices welded away by collapsing short edges.
    pub collapsed: usize,
    /// Zero-area caps removed by flipping.
    pub flipped: usize,
    /// Zero-volume shells (films) removed.
    pub films: usize,
}

fn tri_area(p: &[Point3], t: [u32; 3]) -> f32 {
    // f64: in f32 the cross product of two long, almost parallel edges is
    // rounding noise (about 1e-8 for unit edges), far above the tolerance.
    let [a, b, c] = t.map(|i| p[i as usize].map(f64::from));
    let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let x = [
        e1[1] * e2[2] - e1[2] * e2[1],
        e1[2] * e2[0] - e1[0] * e2[2],
        e1[0] * e2[1] - e1[1] * e2[0],
    ];
    (0.5 * (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt()) as f32
}

/// Area of a triangle as `Mesh::face_area` computes it (f32 Newell, which
/// rounds differently by starting corner): the smallest over the three.
fn newell_area(p: &[Point3], t: [u32; 3]) -> f32 {
    (0..3)
        .map(|r| {
            let o = p[t[r] as usize];
            let mut n = [0.0f32; 3];
            for k in 0..3 {
                let a = sub(p[t[(r + k) % 3] as usize], o);
                let b = sub(p[t[(r + k + 1) % 3] as usize], o);
                n[0] += (a[1] - b[1]) * (a[2] + b[2]);
                n[1] += (a[2] - b[2]) * (a[0] + b[0]);
                n[2] += (a[0] - b[0]) * (a[1] + b[1]);
            }
            0.5 * length(n)
        })
        .fold(f32::INFINITY, f32::min)
}

/// Smallest height of a triangle (twice its area over its longest edge):
/// how far the corner opposite the longest edge is from that edge's line.
fn tri_height(p: &[Point3], t: [u32; 3]) -> f32 {
    let l = (0..3)
        .map(|k| length(sub(p[t[k] as usize], p[t[(k + 1) % 3] as usize])))
        .fold(0.0f32, f32::max);
    if l <= 0.0 {
        return 0.0;
    }
    2.0 * tri_area(p, t) / l
}

/// Degenerate elements as `validate` counts them (`<= 1e-6 × diag`).
pub(crate) fn degenerate_count(m: &Mesh) -> usize {
    let diag = m.bounding_box().map_or(0.0, |b| length(b.size()));
    let eps = 1e-6 * diag.max(1e-6);
    let faces = m.faces().filter(|&f| m.face_area(f) <= eps * eps).count();
    let edges = m
        .edges()
        .filter(|&e| {
            let (a, b) = m.edge_vertices(e);
            length(sub(m.position(a), m.position(b))) <= eps
        })
        .count();
    faces + edges
}

fn find(uf: &mut [u32], mut x: u32) -> u32 {
    while uf[x as usize] != x {
        let p = uf[x as usize];
        uf[x as usize] = uf[p as usize];
        x = p;
    }
    x
}

/// One face of the working soup.
#[derive(Clone)]
struct Poly {
    /// Vertex slots of the input mesh.
    verts: Vec<u32>,
    /// Source half-edge (corner) of each vertex.
    corners: Vec<u32>,
    /// Source face.
    src: u32,
}

/// Removes zero-length edges and zero-area faces (see the module docs).
/// `None` if there is nothing to clean or the clean-up could not keep the
/// guarantees.
pub(crate) fn clean_slivers(m: &Mesh) -> Option<(Mesh, CleanupStats)> {
    let before = degenerate_count(m);
    if before == 0 {
        return None;
    }
    let (mut cur, mut stats) = collapse_and_flip(m, before, true)
        .or_else(|| collapse_and_flip(m, before, false))
        .or_else(|| collapse_and_flip_pinch(m, before))
        .unwrap_or((m.clone(), CleanupStats::default()));
    if degenerate_count(&cur) > 0 {
        if let Some((d, n)) = drop_films(&cur) {
            cur = d;
            stats.films = n;
        }
    }
    (degenerate_count(&cur) < before).then_some((cur, stats))
}

/// Removes closed shells thinner than the clean-up tolerance on average
/// (`|volume| <= area × tol / 2`) that hold a degenerate element: films
/// left where two solids only touch (an intersection of faces that are
/// coplanar up to float noise). The volume removed is below that bound.
fn drop_films(m: &Mesh) -> Option<(Mesh, usize)> {
    let diag = m.bounding_box().map_or(0.0, |b| length(b.size()));
    let eps = 1e-6 * diag.max(1e-6);
    let tol = 1.5 * eps;
    let p = &m.pos;
    let mut out = m.clone();
    let mut n = 0;
    for shell in m.shells() {
        let (mut vol, mut area, mut bad) = (0.0f64, 0.0f64, false);
        for &f in &shell {
            area += m.face_area(f) as f64;
            bad |= m.face_area(f) <= eps * eps;
            let vs: Vec<u32> = m.face_vertices(f).map(|v| v.raw()).collect();
            for i in 1..vs.len().saturating_sub(1) {
                let [a, b, c] = [vs[0], vs[i], vs[i + 1]].map(|v| p[v as usize].map(f64::from));
                vol += (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]))
                    / 6.0;
            }
            for h in m.face_halfedges(f) {
                let (a, b) = (m.from_vertex(h), m.to_vertex(h));
                bad |= length(sub(m.position(a), m.position(b))) <= eps;
            }
        }
        if bad && vol.abs() <= 0.5 * tol as f64 * area {
            for f in shell {
                out.delete_face(f, true).ok()?;
            }
            n += 1;
        }
    }
    if n == 0 {
        return None;
    }
    out.compact();
    Some((out, n))
}

/// Last resort for step 1: collapse short edges even against the link
/// condition, then cancel pairs of faces that became the same polygon with
/// opposite orientation (a zero-volume pocket the collapse closed). Used
/// only if the rebuild is clean.
fn collapse_and_flip_pinch(m: &Mesh, before: usize) -> Option<(Mesh, CleanupStats)> {
    collapse_impl(m, before, false, true)
}

/// Steps 1 and 2; `micro`: also collapse micro-triangles (phase 1).
fn collapse_and_flip(m: &Mesh, before: usize, micro: bool) -> Option<(Mesh, CleanupStats)> {
    collapse_impl(m, before, micro, false)
}

fn collapse_impl(
    m: &Mesh,
    before: usize,
    micro: bool,
    pinch: bool,
) -> Option<(Mesh, CleanupStats)> {
    let diag = m.bounding_box().map_or(0.0, |b| length(b.size()));
    let tol = 1.5e-6 * diag.max(1e-6);
    let pos = &m.pos;
    let nv = m.v_he.len();

    // 1. Collapse short edges one at a time, each only if it keeps the
    //    surface manifold (the link condition: the endpoints' common
    //    neighbours are exactly the third corners of the triangles on the
    //    edge, and no face holds both endpoints apart).
    let mut polys: Vec<Poly> = Vec::with_capacity(m.num_faces());
    let mut vf: Vec<Vec<usize>> = vec![Vec::new(); nv];
    for f in 0..m.f_he.len() {
        let h0 = m.f_he[f];
        if h0 == DEAD {
            continue;
        }
        let mut p = Poly {
            verts: Vec::new(),
            corners: Vec::new(),
            src: f as u32,
        };
        let mut h = h0;
        loop {
            p.verts.push(m.he[h as usize].from);
            p.corners.push(h);
            h = m.he[h as usize].next;
            if h == h0 {
                break;
            }
        }
        for &v in &p.verts {
            vf[v as usize].push(polys.len());
        }
        polys.push(p);
    }
    let mut alive = vec![true; polys.len()];
    let mut collapsed = 0;
    let neighbours = |polys: &[Poly], alive: &[bool], faces: &[usize], v: u32| -> Vec<u32> {
        let mut out = Vec::new();
        for &f in faces.iter().filter(|&&f| alive[f]) {
            let p = &polys[f].verts;
            let n = p.len();
            for i in (0..n).filter(|&i| p[i] == v) {
                out.push(p[(i + 1) % n]);
                out.push(p[(i + n - 1) % n]);
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    };
    let short: Vec<(u32, u32)> = m
        .edges()
        .map(|e| m.edge_vertices(e))
        .filter(|&(a, b)| length(sub(m.position(a), m.position(b))) <= tol)
        .map(|(a, b)| (a.raw(), b.raw()))
        .collect();
    let mut uf: Vec<u32> = (0..nv as u32).collect();
    // Phase 0: the short edges. Phase 1: the shortest edge of each
    // zero-area triangle that is still there but too small to flip (a
    // micro-triangle whose edges are all a bit longer than tol), up to
    // 100 tol long.
    for phase in 0..1 + micro as usize {
        let mut pending = if phase == 0 {
            short.clone()
        } else {
            let mut c = Vec::new();
            for (p, _) in polys
                .iter()
                .zip(&alive)
                .filter(|(p, a)| **a && p.verts.len() == 3)
            {
                let t = [p.verts[0], p.verts[1], p.verts[2]];
                if tri_area(pos, t) > tol * tol && newell_area(pos, t) > tol * tol {
                    continue;
                }
                let len = |k: usize| length(sub(pos[t[k] as usize], pos[t[(k + 1) % 3] as usize]));
                let k = (0..3)
                    .min_by(|&x, &y| len(x).total_cmp(&len(y)))
                    .unwrap_or(0);
                if len(k) <= 100.0 * tol {
                    c.push((t[k], t[(k + 1) % 3]));
                }
            }
            c
        };
        for _round in 0..4 {
            let mut retry = Vec::new();
            for &(a, b) in &pending {
                let (a, b) = (find(&mut uf, a), find(&mut uf, b));
                if a == b {
                    continue;
                }
                let (keep, gone) = (a.min(b), a.max(b));
                let shared: Vec<usize> = vf[keep as usize]
                    .iter()
                    .copied()
                    .filter(|&f| alive[f] && polys[f].verts.contains(&gone))
                    .collect();
                if shared.is_empty() {
                    retry.push((a, b));
                    continue;
                }
                let mut opposite = Vec::new();
                let mut legal = true;
                for &f in &shared {
                    let p = &polys[f].verts;
                    let n = p.len();
                    let i = p.iter().position(|&v| v == keep).unwrap_or(0);
                    let adjacent = p[(i + 1) % n] == gone || p[(i + n - 1) % n] == gone;
                    if !adjacent || p.iter().filter(|&&v| v == keep || v == gone).count() != 2 {
                        legal = false;
                        break;
                    }
                    if n == 3 {
                        opposite.extend(p.iter().copied().filter(|&v| v != keep && v != gone));
                    }
                }
                if !legal && !pinch {
                    retry.push((a, b));
                    continue;
                }
                opposite.sort_unstable();
                opposite.dedup();
                let na = neighbours(&polys, &alive, &vf[keep as usize], keep);
                let nb = neighbours(&polys, &alive, &vf[gone as usize], gone);
                let common: Vec<u32> = na
                    .iter()
                    .copied()
                    .filter(|v| *v != gone && nb.binary_search(v).is_ok())
                    .collect();
                if common != opposite && !pinch {
                    retry.push((a, b));
                    continue;
                }
                // Collapse gone -> keep.
                let moved = std::mem::take(&mut vf[gone as usize]);
                for f in moved {
                    if !alive[f] {
                        continue;
                    }
                    let p = &mut polys[f];
                    for v in p.verts.iter_mut() {
                        if *v == gone {
                            *v = keep;
                        }
                    }
                    let n = p.verts.len();
                    let mut verts = Vec::with_capacity(n);
                    let mut corners = Vec::with_capacity(n);
                    for i in 0..n {
                        if p.verts[i] != p.verts[(i + 1) % n] {
                            verts.push(p.verts[i]);
                            corners.push(p.corners[i]);
                        }
                    }
                    p.verts = verts;
                    p.corners = corners;
                    if p.verts.len() < 3 {
                        alive[f] = false;
                    } else if !vf[keep as usize].contains(&f) {
                        vf[keep as usize].push(f);
                    }
                }
                uf[gone as usize] = keep;
                collapsed += 1;
            }
            if retry.len() == pending.len() {
                break;
            }
            pending = retry;
        }
    }
    if pinch {
        // Cancel reverse-duplicate faces.
        let mut seen: HashMap<Vec<u32>, usize> = HashMap::new();
        for i in 0..polys.len() {
            if !alive[i] {
                continue;
            }
            let v = &polys[i].verts;
            let k = (0..v.len()).min_by_key(|&j| v[j]).unwrap_or(0);
            let fwd: Vec<u32> = (0..v.len()).map(|j| v[(k + j) % v.len()]).collect();
            let rev: Vec<u32> = (0..v.len())
                .map(|j| v[(k + v.len() - j) % v.len()])
                .collect();
            match seen.remove(&rev) {
                Some(o) if alive[o] => {
                    alive[o] = false;
                    alive[i] = false;
                }
                _ => {
                    seen.insert(fwd, i);
                }
            }
        }
    }
    let mut polys: Vec<Poly> = polys
        .into_iter()
        .zip(alive)
        .filter(|(_, a)| *a)
        .map(|(p, _)| p)
        .collect();

    // 2. Flip caps, a few rounds (each round handles caps whose faces no
    //    other cap of the round touched).
    let mut flipped = 0;
    for _ in 0..8 {
        let mut edge: HashMap<(u32, u32), usize> = HashMap::with_capacity(polys.len() * 3);
        for (i, p) in polys.iter().enumerate() {
            let n = p.verts.len();
            for k in 0..n {
                edge.insert((p.verts[k], p.verts[(k + 1) % n]), i);
            }
        }
        let mut touched = vec![false; polys.len()];
        let mut replace: Vec<(usize, usize, Vec<Poly>)> = Vec::new();
        for (ti, t) in polys.iter().enumerate() {
            if t.verts.len() != 3 || touched[ti] {
                continue;
            }
            let tv = [t.verts[0], t.verts[1], t.verts[2]];
            if tri_height(pos, tv) > tol
                || (tri_area(pos, tv) > tol * tol && newell_area(pos, tv) > tol * tol)
            {
                continue;
            }
            // Longest edge (k, k+1); c is the opposite corner.
            let len = |k: usize| length(sub(pos[tv[k] as usize], pos[tv[(k + 1) % 3] as usize]));
            let k = (0..3)
                .max_by(|&x, &y| len(x).total_cmp(&len(y)))
                .unwrap_or(0);
            let (a, b, ci) = (tv[k], tv[(k + 1) % 3], (k + 2) % 3);
            let c = tv[ci];
            let Some(&pi) = edge.get(&(b, a)) else {
                continue;
            };
            if pi == ti || touched[pi] {
                continue;
            }
            let p = &polys[pi];
            if p.verts.contains(&c) {
                continue;
            }
            let n = p.verts.len();
            let Some(bi) = (0..n).find(|&i| p.verts[i] == b && p.verts[(i + 1) % n] == a) else {
                continue;
            };
            // Cycle c, a, ..., b (P from a around to b), fan from c.
            let mut ring: Vec<(u32, u32)> = vec![(c, t.corners[ci])];
            for s in 1..=n {
                let i = (bi + s) % n;
                ring.push((p.verts[i], p.corners[i]));
            }
            // The new edges c-x inside the fan must not exist yet.
            if ring[2..ring.len() - 1]
                .iter()
                .any(|&(x, _)| edge.contains_key(&(c, x)) || edge.contains_key(&(x, c)))
            {
                continue;
            }
            let fans: Vec<Poly> = (1..ring.len() - 1)
                .map(|i| Poly {
                    verts: vec![ring[0].0, ring[i].0, ring[i + 1].0],
                    corners: vec![ring[0].1, ring[i].1, ring[i + 1].1],
                    src: p.src,
                })
                .collect();
            if fans.iter().any(|f| {
                let t = [f.verts[0], f.verts[1], f.verts[2]];
                tri_area(pos, t) <= tol * tol || newell_area(pos, t) <= tol * tol
            }) {
                continue;
            }
            touched[ti] = true;
            touched[pi] = true;
            replace.push((ti, pi, fans));
        }
        if replace.is_empty() {
            break;
        }
        flipped += replace.len();
        let mut drop = vec![false; polys.len()];
        let mut added = Vec::new();
        for (ti, pi, fans) in replace {
            drop[ti] = true;
            drop[pi] = true;
            added.extend(fans);
        }
        let mut next: Vec<Poly> = polys
            .into_iter()
            .zip(drop)
            .filter(|(_, d)| !d)
            .map(|(p, _)| p)
            .collect();
        next.extend(added);
        polys = next;
    }

    // 3. Rebuild over the used vertices, carrying every layer.
    let mut new_id = vec![NONE; nv];
    let mut vslot: Vec<u32> = Vec::new();
    let mut flat: Vec<u32> = Vec::new();
    let mut corner_he: Vec<u32> = Vec::new();
    let mut offsets: Vec<u32> = vec![0];
    let mut face_src: Vec<u32> = Vec::with_capacity(polys.len());
    for p in &polys {
        for (&v, &h) in p.verts.iter().zip(&p.corners) {
            if new_id[v as usize] == NONE {
                new_id[v as usize] = vslot.len() as u32;
                vslot.push(v);
            }
            flat.push(new_id[v as usize]);
            corner_he.push(h);
        }
        offsets.push(flat.len() as u32);
        face_src.push(p.src);
    }
    let positions: Vec<Point3> = vslot.iter().map(|&v| pos[v as usize]).collect();
    let (mut out, report) = Mesh::from_flat_polygons(&positions, &flat, &offsets).ok()?;
    if !report.is_clean() {
        return None;
    }
    let vsrc: Vec<u32> = report
        .vertex_origin
        .iter()
        .map(|&i| vslot[i as usize])
        .collect();
    let csrc: Vec<u32> = report
        .corner_origin
        .iter()
        .map(|&c| {
            if c == NONE {
                NONE
            } else {
                corner_he[c as usize]
            }
        })
        .collect();
    let fsrc: Vec<u32> = report
        .face_origin
        .iter()
        .map(|&i| face_src[i as usize])
        .collect();
    let gather = |l: &AttrLayers, src: &[u32]| AttrLayers {
        layers: l
            .layers
            .iter()
            .map(|(n, d)| (n.clone(), d.gather(src)))
            .collect(),
    };
    out.vattrs = gather(&m.vattrs, &vsrc);
    out.cattrs = gather(&m.cattrs, &csrc);
    out.fattrs = gather(&m.fattrs, &fsrc);
    out.weights = m.weights.as_ref().map(|w| w.gather(&vsrc));
    if out.validate().is_err()
        || !out.boundary_loops().is_empty()
        || degenerate_count(&out) >= before
    {
        return None;
    }
    Some((
        out,
        CleanupStats {
            collapsed,
            flipped,
            films: 0,
        },
    ))
}
