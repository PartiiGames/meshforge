//! Output assembly: keep the patches the operation selects, build the
//! half-edge mesh, and carry attribute layers and skin weights across.

use super::classify::Label;
use super::exact::HPoint;
use super::input::Operand;
use super::intersect::Loc;
use super::{BooleanError, BooleanOp, BooleanOptions, SubMesh};
use crate::attr::{AttrData, AttrDomain, AttrKind, MATERIAL, NORMAL};
use crate::mesh::Mesh;
use crate::skin::SkinWeights;
use crate::VertId;

/// Weighted source of an output corner or vertex: up to three elements of
/// one operand.
#[derive(Clone, Copy, Debug)]
struct Src {
    side: u8,
    idx: [u32; 3],
    w: [f32; 3],
    /// Negate normals (flipped face).
    neg: bool,
}

impl Src {
    fn one(side: usize, i: u32) -> Src {
        Src {
            side: side as u8,
            idx: [i; 3],
            w: [1.0, 0.0, 0.0],
            neg: false,
        }
    }
}

/// Whether mesh `s`'s sub-triangle with `label` is kept, and flipped.
fn keep(op: BooleanOp, s: usize, l: Label) -> Option<bool> {
    use Label::*;
    match (op, s, l) {
        (BooleanOp::Union, 0, Out | Same) | (BooleanOp::Union, 1, Out) => Some(false),
        (BooleanOp::Intersection, 0, In | Same) | (BooleanOp::Intersection, 1, In) => Some(false),
        (BooleanOp::Difference, 0, Out | Opposite) => Some(false),
        (BooleanOp::Difference, 1, In) => Some(true),
        _ => None,
    }
}

/// Barycentric weights of point `p` in the triangle `c` (projected on the
/// dominant plane `pr`), clamped to the triangle.
fn bary(c: [&HPoint; 3], p: &HPoint, i: usize, j: usize) -> [f32; 3] {
    let q = |x: &HPoint| [x.approx[i], x.approx[j]];
    let (a, b, cc, pp) = (q(c[0]), q(c[1]), q(c[2]), q(p));
    let area = |u: [f64; 2], v: [f64; 2], w: [f64; 2]| {
        (v[0] - u[0]) * (w[1] - u[1]) - (v[1] - u[1]) * (w[0] - u[0])
    };
    let tot = area(a, b, cc);
    if tot == 0.0 || !tot.is_finite() {
        return [1.0 / 3.0; 3];
    }
    let w = [
        (area(pp, b, cc) / tot).max(0.0),
        (area(a, pp, cc) / tot).max(0.0),
        (area(a, b, pp) / tot).max(0.0),
    ];
    let s = w[0] + w[1] + w[2];
    if s <= 0.0 || !s.is_finite() {
        return [1.0 / 3.0; 3];
    }
    w.map(|x| (x / s) as f32)
}

/// Parameter of `p` along segment `a`-`b` (0 at a), clamped.
fn along(a: &HPoint, b: &HPoint, p: &HPoint) -> f32 {
    let d: [f64; 3] = std::array::from_fn(|k| b.approx[k] - a.approx[k]);
    let e: [f64; 3] = std::array::from_fn(|k| p.approx[k] - a.approx[k]);
    let dd = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    if dd <= 0.0 || !dd.is_finite() {
        return 0.0;
    }
    (((d[0] * e[0] + d[1] * e[1] + d[2] * e[2]) / dd).clamp(0.0, 1.0)) as f32
}

fn interp(dst: &mut AttrData, i: usize, src: &AttrData, s: &Src, is_normal: bool) {
    let w = s.w;
    let ix = s.idx.map(|x| x as usize);
    let sign = if s.neg && is_normal { -1.0 } else { 1.0 };
    macro_rules! lin {
        ($d:expr, $sv:expr, $n:expr) => {{
            let mut acc = [0f32; $n];
            for k in 0..3 {
                if w[k] != 0.0 {
                    for c in 0..$n {
                        acc[c] += w[k] * $sv[ix[k]][c];
                    }
                }
            }
            $d[i] = acc.map(|x| x * sign);
        }};
    }
    match (dst, src) {
        (AttrData::F32(d), AttrData::F32(sv)) => {
            d[i] = (0..3).map(|k| w[k] * sv[ix[k]]).sum::<f32>() * sign
        }
        (AttrData::Vec2(d), AttrData::Vec2(sv)) => lin!(d, sv, 2),
        (AttrData::Vec3(d), AttrData::Vec3(sv)) => lin!(d, sv, 3),
        (AttrData::Vec4(d), AttrData::Vec4(sv)) => lin!(d, sv, 4),
        (AttrData::I32(d), AttrData::I32(sv)) => {
            let k = (0..3).max_by(|&a, &b| w[a].total_cmp(&w[b])).unwrap_or(0);
            d[i] = sv[ix[k]];
        }
        _ => {}
    }
}

/// Union of the layer names of a domain, with the kind of the first holder.
fn layer_names(ops: &[Operand; 2], d: AttrDomain) -> Vec<(String, AttrKind)> {
    let mut out: Vec<(String, AttrKind)> = Vec::new();
    for op in ops {
        for n in op.mesh.attr_names(d) {
            if !out.iter().any(|(x, _)| x == n) {
                let k = op.mesh.attr(d, n).map_or(AttrKind::F32, |l| l.kind());
                out.push((n.to_string(), k));
            }
        }
    }
    out
}

/// Fills layer `name` of domain `d` on `out` from per-slot sources.
fn fill_layer(
    out: &mut Mesh,
    ops: &[Operand; 2],
    d: AttrDomain,
    name: &str,
    kind: AttrKind,
    srcs: &dyn Fn(usize) -> Option<Src>,
) {
    let len = out.domain_len(d);
    let mut data = AttrData::new(kind, len);
    if let (AttrData::I32(v), true) = (&mut data, name == MATERIAL) {
        v.fill(-1);
    }
    let layers = [ops[0].mesh.attr(d, name), ops[1].mesh.attr(d, name)];
    let is_normal = name == NORMAL;
    for i in 0..len {
        if let Some(s) = srcs(i) {
            if let Some(l) = layers[s.side as usize] {
                if l.kind() == kind {
                    interp(&mut data, i, l, &s, is_normal);
                }
            }
        }
    }
    let _ = out.set_attr(d, name, data);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn assemble(
    ops: &[Operand; 2],
    subs: &[SubMesh],
    labels: &[Vec<Label>; 2],
    pts: &[HPoint],
    ploc: &[[Loc; 2]],
    rep: &[u32],
    nva: u32,
    scale: f64,
    op: BooleanOp,
    opts: &BooleanOptions,
) -> Result<(Mesh, Vec<String>), BooleanError> {
    let nv = rep.len();
    let mut vmap: Vec<u32> = vec![u32::MAX; pts.len()];
    let mut vpid: Vec<u32> = Vec::new();
    let mut corners: Vec<u32> = Vec::new();
    let mut offsets: Vec<u32> = vec![0];
    let mut groups: Vec<u32> = Vec::new();
    let mut face_src: Vec<(u8, u32)> = Vec::new();
    let mut csrc: Vec<Src> = Vec::new();
    let vert = |pid: u32, vmap: &mut Vec<u32>, vpid: &mut Vec<u32>| -> u32 {
        if vmap[pid as usize] == u32::MAX {
            vmap[pid as usize] = vpid.len() as u32;
            vpid.push(pid);
        }
        vmap[pid as usize]
    };
    for s in 0..2 {
        let o = &ops[s];
        let sm = &subs[s];
        let lab = &labels[s];
        let base = if s == 0 { 0 } else { nva };
        for f in 0..o.mesh.face_slots() {
            let (t0, t1) = (o.face_tris[f] as usize, o.face_tris[f + 1] as usize);
            if t0 == t1 {
                continue;
            }
            let first = lab[sm.off[t0] as usize];
            let intact = !opts.triangulate_all
                && (t0..t1).all(|t| !sm.split[t] && lab[sm.off[t] as usize] == first);
            if intact {
                let Some(flip) = keep(op, s, first) else {
                    continue;
                };
                let mut fc: Vec<(u32, Src)> = o
                    .mesh
                    .face_halfedges(crate::FaceId(f as u32))
                    .map(|h| {
                        let v = o.mesh.from_vertex(h).0;
                        (rep[(base + v) as usize], Src::one(s, h.0))
                    })
                    .collect();
                if flip {
                    fc.reverse();
                }
                for (pid, mut src) in fc {
                    src.neg = flip;
                    corners.push(vert(pid, &mut vmap, &mut vpid));
                    csrc.push(src);
                }
                offsets.push(corners.len() as u32);
                groups.push(s as u32);
                face_src.push((s as u8, f as u32));
                continue;
            }
            for t in t0..t1 {
                let he = o.tri_he[t];
                let tc = o.tris[t].map(|v| rep[(base + v) as usize]);
                let pr = o.planes[t].projection();
                for st in sm.off[t] as usize..sm.off[t + 1] as usize {
                    let Some(flip) = keep(op, s, lab[st]) else {
                        continue;
                    };
                    let mut tri = sm.tris[st];
                    if flip {
                        tri.swap(1, 2);
                    }
                    for &pid in &tri {
                        let w = if let Some(k) = tc.iter().position(|&c| c == pid) {
                            let mut w = [0.0; 3];
                            w[k] = 1.0;
                            w
                        } else {
                            bary(tc.map(|c| &pts[c as usize]), &pts[pid as usize], pr.i, pr.j)
                        };
                        corners.push(vert(pid, &mut vmap, &mut vpid));
                        csrc.push(Src {
                            side: s as u8,
                            idx: he,
                            w,
                            neg: flip,
                        });
                    }
                    offsets.push(corners.len() as u32);
                    groups.push(s as u32);
                    face_src.push((s as u8, f as u32));
                }
            }
        }
    }

    // Positions: input vertices keep their exact float32 position.
    let positions: Vec<[f32; 3]> = vpid
        .iter()
        .map(|&pid| {
            let p = pid as usize;
            if p < nva as usize {
                ops[0].mesh.position(VertId(pid))
            } else if p < nv {
                ops[1].mesh.position(VertId(pid - nva))
            } else {
                pts[p].approx.map(|x| (x / scale) as f32)
            }
        })
        .collect();
    let (mut mesh, report) =
        Mesh::from_flat_polygons_grouped(&positions, &corners, &offsets, &groups)
            .map_err(BooleanError::Build)?;

    // Vertex sources, per side (None if that side has no source).
    let vsrc = |pid: u32, side: usize| -> Option<Src> {
        let p = pid as usize;
        if p < nv {
            let s = if p < nva as usize { 0 } else { 1 };
            if s != side {
                return None;
            }
            return Some(Src::one(s, if s == 0 { pid } else { pid - nva }));
        }
        let o = &ops[side];
        match ploc[p - nv][side] {
            Loc::V(v) => Some(Src::one(side, v)),
            Loc::E(e) => {
                let t = o.edge_tris[e as usize][0];
                let i = (0..3).find(|&i| o.tri_edges[t as usize][i] == e)?;
                let (a, b) = o.edge_verts(t, i);
                let base = if side == 0 { 0 } else { nva };
                let x = along(
                    &pts[(base + a) as usize],
                    &pts[(base + b) as usize],
                    &pts[p],
                );
                Some(Src {
                    side: side as u8,
                    idx: [a, b, b],
                    w: [1.0 - x, x, 0.0],
                    neg: false,
                })
            }
            Loc::F(t) => {
                let tv = o.tris[t as usize];
                let base = if side == 0 { 0 } else { nva };
                let pr = o.planes[t as usize].projection();
                let w = bary(tv.map(|v| &pts[(base + v) as usize]), &pts[p], pr.i, pr.j);
                Some(Src {
                    side: side as u8,
                    idx: tv,
                    w,
                    neg: false,
                })
            }
        }
    };

    for (name, kind) in layer_names(ops, AttrDomain::Face) {
        let has = [
            ops[0].mesh.attr(AttrDomain::Face, &name).is_some(),
            ops[1].mesh.attr(AttrDomain::Face, &name).is_some(),
        ];
        let f = |i: usize| {
            let fin = *report.face_origin.get(i)? as usize;
            let (s, f) = face_src[fin];
            has[s as usize].then(|| Src::one(s as usize, f))
        };
        fill_layer(&mut mesh, ops, AttrDomain::Face, &name, kind, &f);
    }
    for (name, kind) in layer_names(ops, AttrDomain::Corner) {
        let f = |h: usize| {
            let c = *report.corner_origin.get(h)?;
            (c != u32::MAX).then(|| csrc[c as usize])
        };
        fill_layer(&mut mesh, ops, AttrDomain::Corner, &name, kind, &f);
    }
    for (name, kind) in layer_names(ops, AttrDomain::Vertex) {
        let has = [
            ops[0].mesh.attr(AttrDomain::Vertex, &name).is_some(),
            ops[1].mesh.attr(AttrDomain::Vertex, &name).is_some(),
        ];
        let f = |v: usize| {
            let vin = *report.vertex_origin.get(v)? as usize;
            let pid = vpid[vin];
            (0..2).find_map(|s| if has[s] { vsrc(pid, s) } else { None })
        };
        fill_layer(&mut mesh, ops, AttrDomain::Vertex, &name, kind, &f);
    }
    if ops.iter().any(|o| o.mesh.skin_weights().is_some()) {
        let mut sw = SkinWeights::new(mesh.vertex_slots());
        for v in 0..mesh.vertex_slots() {
            let Some(&vin) = report.vertex_origin.get(v) else {
                continue;
            };
            let pid = vpid[vin as usize];
            for s in 0..2 {
                let (Some(w), Some(src)) = (ops[s].mesh.skin_weights(), vsrc(pid, s)) else {
                    continue;
                };
                let k = (0..3)
                    .max_by(|&a, &b| src.w[a].total_cmp(&src.w[b]))
                    .unwrap_or(0);
                let _ = sw.set(v, w.get(src.idx[k] as usize));
                break;
            }
        }
        let _ = mesh.set_skin_weights(sw);
    }
    let mut warnings = Vec::new();
    if mesh.num_faces() == 0 {
        warnings.push(format!("boolean {}: the result is empty", op.as_str()));
    }
    Ok((mesh, warnings))
}
