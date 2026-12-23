//! Output assembly shared by edge and vertex bevel (and array/solidify).
//!
//! The planners describe the result as a polygon soup over the original
//! vertex slots plus appended new vertices, with a recipe per new vertex
//! (a weighted blend of original vertices, for vertex layers and skin
//! weights), a source corner frame per output corner (for corner layers),
//! and a source face per output face (for face layers). [`Out::finish`]
//! rebuilds the half-edge mesh from that soup with the standard builder and
//! fills every layer.
//!
//! Handle policy: the input has no tombstones (the caller compacts first),
//! so output vertex `i < nv` is input vertex `i` and output face `f < nf` is
//! input face `f` (shrunk). Bevelled vertices that are no longer used become
//! tombstones; new vertices and faces are appended.

use super::super::util::{Lin, WeightAcc};
use crate::attr::{AttrData, AttrDomain, AttrKind, AttrLayers, NORMAL};
use crate::math::{add, dot, normalize, sub, Point3, Vec3};
use crate::mesh::{Mesh, NONE};
use crate::skin::SkinWeights;
use crate::{FaceId, VertId};

/// A corner value: `c[h] + a (c[next h] - c[h]) + b (c[prev h] - c[h])`,
/// where `h` is the original half-edge leaving the frame's corner vertex
/// inside the source face.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CornerSrc {
    pub(crate) h: u32,
    pub(crate) a: f32,
    pub(crate) b: f32,
}

pub(crate) struct Out<'m> {
    pub(crate) m: &'m Mesh,
    pub(crate) nv: usize,
    pub(crate) pos: Vec<Point3>,
    /// Recipes of new vertices (`index - nv`), CSR.
    rec_off: Vec<u32>,
    rec: Vec<(u32, f32)>,
    corners: Vec<u32>,
    offsets: Vec<u32>,
    csrc: Vec<CornerSrc>,
    /// Source face (original slot) per output face, for face layers.
    fsrc: Vec<u32>,
    /// Original vertices that are replaced (tombstoned unless still used).
    pub(crate) removed: Vec<bool>,
    /// The soup is this many disjoint copies of its first tile (array):
    /// [`Out::finish`] then builds one tile and repeats it.
    #[cfg(feature = "modifiers")]
    pub(crate) tiles: usize,
    /// The soup's edge pairing when the caller knows it (solidify): the
    /// builder checks it and then skips its own pairing.
    #[cfg(feature = "modifiers")]
    pub(crate) partner: Option<Vec<u32>>,
    /// With `partner`: the caller promises the soup is a closed manifold
    /// (see [`Mesh::from_closed_paired`]).
    #[cfg(feature = "modifiers")]
    pub(crate) closed: bool,
}

impl<'m> Out<'m> {
    pub(crate) fn new(m: &'m Mesh) -> Self {
        let nv = m.vertex_slots();
        Out {
            m,
            nv,
            pos: m.pos.clone(),
            rec_off: vec![0],
            rec: Vec::new(),
            corners: Vec::with_capacity(m.halfedge_slots() + 16),
            offsets: {
                let mut o = Vec::with_capacity(m.face_slots() + 16);
                o.push(0);
                o
            },
            csrc: Vec::with_capacity(m.halfedge_slots() + 16),
            fsrc: Vec::with_capacity(m.face_slots() + 16),
            removed: vec![false; nv],
            #[cfg(feature = "modifiers")]
            tiles: 1,
            #[cfg(feature = "modifiers")]
            partner: None,
            #[cfg(feature = "modifiers")]
            closed: false,
        }
    }

    /// Appends a vertex at `p` with a blend `recipe` over **original**
    /// vertices (weights are clamped to >= 0 and renormalised).
    pub(crate) fn add_vertex(&mut self, p: Point3, recipe: &[(u32, f32)]) -> u32 {
        let id = self.pos.len() as u32;
        self.pos.push(p);
        let s: f32 = recipe.iter().map(|x| x.1.max(0.0)).sum();
        if s > 0.0 && s.is_finite() {
            for &(v, w) in recipe {
                if w > 0.0 {
                    self.rec.push((v, w / s));
                }
            }
        } else if let Some(&(v, _)) = recipe.first() {
            self.rec.push((v, 1.0));
        }
        self.rec_off.push(self.rec.len() as u32);
        id
    }

    /// Recipe of output vertex `v` over original vertices.
    pub(crate) fn recipe(&self, v: u32) -> &[(u32, f32)] {
        let i = v as usize;
        if i < self.nv {
            return std::slice::from_ref(&IDENT[0]);
        }
        let k = i - self.nv;
        &self.rec[self.rec_off[k] as usize..self.rec_off[k + 1] as usize]
    }

    /// `sum w_i * recipe(v_i)`, merged by source vertex.
    pub(crate) fn blend(&self, parts: &[(u32, f32)]) -> Vec<(u32, f32)> {
        let mut out: Vec<(u32, f32)> = Vec::with_capacity(parts.len() * 3);
        for &(v, w) in parts {
            if w <= 0.0 {
                continue;
            }
            let r = self.recipe(v);
            for &(s, x) in r {
                let s = if v as usize >= self.nv { s } else { v };
                match out.iter_mut().find(|e| e.0 == s) {
                    Some(e) => e.1 += w * x,
                    None => out.push((s, w * x)),
                }
            }
        }
        out
    }

    /// Corner frame coefficients of point `p` for half-edge `h` (leaving
    /// the corner vertex inside its face): least squares in the basis of the
    /// two face edges at that corner.
    pub(crate) fn frame(&self, h: u32, p: Point3) -> CornerSrc {
        let m = self.m;
        let x = m.pos[m.he[h as usize].from as usize];
        let n = m.pos[m.he[(h ^ 1) as usize].from as usize];
        let pv = m.pos[m.he[m.he[h as usize].prev as usize].from as usize];
        let (e1, e2, d) = (sub(n, x), sub(pv, x), sub(p, x));
        let (g11, g12, g22) = (dot(e1, e1), dot(e1, e2), dot(e2, e2));
        let det = g11 * g22 - g12 * g12;
        let (r1, r2) = (dot(d, e1), dot(d, e2));
        if det.abs() <= 1e-12 * (g11 * g22).max(1e-30) || !det.is_finite() {
            return CornerSrc { h, a: 0.0, b: 0.0 };
        }
        let a = (r1 * g22 - r2 * g12) / det;
        let b = (r2 * g11 - r1 * g12) / det;
        if a.is_finite() && b.is_finite() {
            CornerSrc { h, a, b }
        } else {
            CornerSrc { h, a: 0.0, b: 0.0 }
        }
    }

    /// Appends a face whose corner `i` copies the corner layers of original
    /// half-edge `src[i]` exactly (no re-projection).
    #[cfg(feature = "modifiers")]
    pub(crate) fn push_face_copy(&mut self, verts: &[u32], src: &[u32], src_face: u32) {
        debug_assert_eq!(verts.len(), src.len());
        for (&v, &h) in verts.iter().zip(src) {
            self.corners.push(v);
            self.csrc.push(CornerSrc { h, a: 0.0, b: 0.0 });
        }
        self.offsets.push(self.corners.len() as u32);
        self.fsrc.push(src_face);
    }

    /// Appends a face. `frames[i]` is the corner frame half-edge for corner
    /// `i`; `src_face` provides the face layers. Consecutive duplicate
    /// vertices are dropped; faces left with fewer than 3 are skipped.
    /// Returns whether a face was added.
    pub(crate) fn push_face(&mut self, verts: &[u32], frames: &[u32], src_face: u32) -> bool {
        debug_assert_eq!(verts.len(), frames.len());
        let n = verts.len();
        let mut keep: Vec<usize> = Vec::with_capacity(n);
        for i in 0..n {
            if keep.last().is_some_and(|&j| verts[j] == verts[i]) {
                continue;
            }
            keep.push(i);
        }
        while keep.len() > 1 && verts[keep[0]] == verts[*keep.last().expect("non-empty")] {
            keep.pop();
        }
        if keep.len() < 3 {
            return false;
        }
        for &i in &keep {
            let v = verts[i];
            self.corners.push(v);
            let c = self.frame(frames[i], self.pos[v as usize]);
            self.csrc.push(c);
        }
        self.offsets.push(self.corners.len() as u32);
        self.fsrc.push(src_face);
        true
    }

    /// Builds the mesh and fills every layer. Returns the new mesh and the
    /// output face count of the original faces (`nf`): faces `>= nf` are new.
    pub(crate) fn finish(self, harden: bool, nf: usize) -> Result<(Mesh, Vec<u32>), String> {
        self.finish_with_vertex_origin(harden, nf).map(|(m, f, _)| (m, f))
    }

    /// [`Out::finish`], also returning each output vertex's soup vertex
    /// (the builder's `vertex_origin`: split copies share their origin).
    pub(crate) fn finish_with_vertex_origin(
        self,
        harden: bool,
        nf: usize,
    ) -> Result<(Mesh, Vec<u32>, Vec<u32>), String> {
        let m = self.m;
        #[cfg(feature = "modifiers")]
        let built = match &self.partner {
            Some(p) if self.tiles == 1 && self.closed && !p.contains(&NONE) => {
                Mesh::from_closed_paired(self.pos, &self.corners, &self.offsets, p)
            }
            Some(p) if self.tiles == 1 => {
                Mesh::from_flat_polygons_paired(self.pos, &self.corners, &self.offsets, p)
            }
            _ => Mesh::from_flat_polygons_tiled(self.pos, &self.corners, &self.offsets, self.tiles),
        };
        #[cfg(not(feature = "modifiers"))]
        let built = Mesh::from_flat_polygons(&self.pos, &self.corners, &self.offsets);
        let (mut nm, rep) = built.map_err(|e| e.to_string())?;
        if !rep.dropped_faces.is_empty() && rep.dropped_faces.iter().any(|&f| (f as usize) < nf) {
            return Err("an original face collapsed while rebuilding".into());
        }
        let nvo = nm.vertex_slots();
        let nfo = nm.face_slots();
        let nho = nm.halfedge_slots();
        let nv = self.nv;
        // Vertex layers and skin weights.
        let vsrc = |i: usize| -> Src<'_> {
            let o = rep.vertex_origin[i] as usize;
            if o < nv {
                Src::Copy(o as u32)
            } else {
                let k = o - nv;
                Src::Blend(&self.rec[self.rec_off[k] as usize..self.rec_off[k + 1] as usize])
            }
        };
        nm.vattrs = map_layers(&m.vattrs, nvo, vsrc);
        if let Some(w) = &m.weights {
            let mut out = SkinWeights::new(0);
            for i in 0..nvo {
                match vsrc(i) {
                    Src::Copy(s) => out.push(w.get(s as usize)).ok(),
                    Src::Blend(r) => {
                        let mut acc = WeightAcc::new();
                        for &(s, x) in r {
                            acc.add(x, w.get(s as usize));
                        }
                        let (b, k) = acc.finish();
                        out.push(&b[..k as usize]).ok()
                    }
                    _ => out.push(&[]).ok(),
                };
            }
            nm.weights = Some(out.into());
        }
        // Face layers.
        nm.fattrs = map_layers(&m.fattrs, nfo, |f| {
            Src::Copy(self.fsrc[rep.face_origin[f] as usize])
        });
        // Corner layers.
        nm.cattrs = map_layers(&m.cattrs, nho, |h| {
            let c = rep.corner_origin[h];
            if c == NONE {
                return Src::Default;
            }
            let s = self.csrc[c as usize];
            let x = &m.he[s.h as usize];
            Src::Frame {
                h0: s.h,
                h1: x.next,
                h2: x.prev,
                a: s.a,
                b: s.b,
            }
        });
        for d in [AttrDomain::Vertex, AttrDomain::Corner] {
            if let Some(AttrData::Vec3(v)) = nm.attr_mut(d, NORMAL) {
                for n in v.iter_mut() {
                    *n = normalize(*n);
                }
            }
        }
        // Sharp edges survive where an output edge still lies on a sharp
        // input edge: its two ends come (by their recipes) only from that
        // edge's two vertices, one from each side (a bevelled stretch of
        // the edge, a copy's edge); edges a bevel replaced are gone.
        if !m.sharp.is_empty() {
            let src = |i: usize| -> (u32, u32, u32) {
                // Up to two distinct source vertices (u32::MAX = none), and
                // how many there are (3 = more than two).
                let o = rep.vertex_origin[i] as usize;
                if o < nv {
                    return (o as u32, u32::MAX, 1);
                }
                let r = &self.rec[self.rec_off[o - nv] as usize..self.rec_off[o - nv + 1] as usize];
                let (mut x, mut y, mut n) = (u32::MAX, u32::MAX, 0u32);
                for &(v, _) in r {
                    if v == x || v == y {
                        continue;
                    }
                    match n {
                        0 => x = v,
                        1 => y = v,
                        _ => return (x, y, 3),
                    }
                    n += 1;
                }
                (x, y, n)
            };
            for e in 0..nho / 2 {
                let (ha, hb) = (nm.he[2 * e], nm.he[2 * e + 1]);
                if ha.from == crate::mesh::DEAD || hb.from == crate::mesh::DEAD {
                    continue;
                }
                let (a, b) = (src(ha.from as usize), src(hb.from as usize));
                if a.2 == 0 || b.2 == 0 || a.2 > 2 || b.2 > 2 {
                    continue;
                }
                // The union of both ends' sources must be exactly two
                // vertices p, q.
                let mut u = [u32::MAX; 4];
                let mut k = 0;
                for v in [a.0, a.1, b.0, b.1] {
                    if v != u32::MAX && !u[..k].contains(&v) {
                        u[k] = v;
                        k += 1;
                    }
                }
                if k != 2 {
                    continue;
                }
                if let Some(h) = m.find_halfedge(VertId(u[0]), VertId(u[1])) {
                    if m.is_sharp(h.edge()) {
                        nm.set_sharp_raw(e, true);
                    }
                }
            }
        }
        // Original vertices that were replaced become tombstones.
        for v in 0..nv {
            if self.removed[v] && nm.v_he[v] == NONE {
                nm.delete_isolated_vertex(VertId(v as u32))
                    .map_err(|e| e.to_string())?;
            }
        }
        let origin: Vec<u32> = rep.face_origin.clone();
        if harden {
            harden_normals(&mut nm, &origin, nf);
        }
        Ok((nm, origin, rep.vertex_origin))
    }
}

/// Vertex layers and skin weights of a vertex added with the recipe
/// `[(v, 1.0)]` for every vertex `v` of `m`, exactly as [`Out::finish`]
/// computes them (array copies after the first).
#[cfg(feature = "modifiers")]
pub(crate) fn copied_vertex_layers(m: &Mesh) -> (AttrLayers, Option<SkinWeights>) {
    let nv = m.vertex_slots();
    let rec: Vec<(u32, f32)> = (0..nv as u32).map(|v| (v, 1.0)).collect();
    let mut layers = map_layers(&m.vattrs, nv, |i| Src::Blend(&rec[i..i + 1]));
    for (name, d) in &mut layers.layers {
        if name == NORMAL {
            if let AttrData::Vec3(v) = &mut **d {
                for n in v.iter_mut() {
                    *n = normalize(*n);
                }
            }
        }
    }
    let weights = m.weights.as_ref().map(|w| {
        let mut out = SkinWeights::new(0);
        for v in 0..nv {
            let mut acc = WeightAcc::new();
            acc.add(1.0, w.get(v));
            let (b, k) = acc.finish();
            out.push(&b[..k as usize]).ok();
        }
        out
    });
    (layers, weights)
}

static IDENT: [(u32, f32); 1] = [(0, 1.0)];

enum Src<'a> {
    Default,
    Copy(u32),
    Blend(&'a [(u32, f32)]),
    Frame {
        h0: u32,
        h1: u32,
        h2: u32,
        a: f32,
        b: f32,
    },
}

fn map_layers<'a>(
    src: &AttrLayers,
    n: usize,
    get: impl Fn(usize) -> Src<'a> + Sync + Send,
) -> AttrLayers {
    AttrLayers {
        layers: src
            .layers
            .iter()
            .map(|(name, d)| (name.clone(), map_layer(d, n, &get).into()))
            .collect(),
    }
}

fn mix<T: Lin>(v: &[T], s: &Src<'_>) -> T {
    match *s {
        Src::Default => T::default(),
        Src::Copy(i) => v[i as usize],
        Src::Blend(r) => {
            let mut acc = T::default();
            for &(i, w) in r {
                T::axpy(&mut acc, w, v[i as usize]);
            }
            acc
        }
        Src::Frame { h0, h1, h2, a, b } => {
            let mut acc = T::default();
            T::axpy(&mut acc, 1.0 - a - b, v[h0 as usize]);
            T::axpy(&mut acc, a, v[h1 as usize]);
            T::axpy(&mut acc, b, v[h2 as usize]);
            acc
        }
    }
}

/// Each output element `i` of `d` from `get(i)` (in parallel; every element
/// is independent, so the result does not depend on the thread count).
fn map_layer<'a>(
    d: &AttrData,
    n: usize,
    get: &(impl Fn(usize) -> Src<'a> + Sync + Send),
) -> AttrData {
    fn lin<'a, T: Lin>(v: &[T], n: usize, get: &(impl Fn(usize) -> Src<'a> + Sync)) -> Vec<T> {
        let mut o = vec![T::default(); n];
        super::super::util::fill(&mut o, |i| mix(v, &get(i)));
        o
    }
    match d {
        AttrData::F32(v) => AttrData::F32(lin(v, n, get)),
        AttrData::Vec2(v) => AttrData::Vec2(lin(v, n, get)),
        AttrData::Vec3(v) => AttrData::Vec3(lin(v, n, get)),
        AttrData::Vec4(v) => AttrData::Vec4(lin(v, n, get)),
        AttrData::I32(v) => AttrData::I32(
            (0..n)
                .map(|i| match get(i) {
                    Src::Default => 0,
                    Src::Copy(s) => v[s as usize],
                    Src::Blend(r) => r
                        .iter()
                        .max_by(|a, b| a.1.total_cmp(&b.1))
                        .map_or(0, |&(s, _)| v[s as usize]),
                    Src::Frame { h0, .. } => v[h0 as usize],
                })
                .collect(),
        ),
    }
}

/// Corner normals: original faces flat; bevel faces take the normal of the
/// original faces at their border vertices and smooth normals inside.
fn harden_normals(m: &mut Mesh, origin: &[u32], nf: usize) {
    let nfo = m.face_slots();
    let bevel: Vec<bool> = (0..nfo).map(|f| origin[f] as usize >= nf).collect();
    let newell: Vec<Vec3> = (0..nfo)
        .map(|f| {
            if m.is_face_alive(FaceId(f as u32)) {
                m.face_newell(FaceId(f as u32))
            } else {
                [0.0; 3]
            }
        })
        .collect();
    let nv = m.vertex_slots();
    let mut hard = vec![[0.0f32; 3]; nv];
    let mut soft = vec![[0.0f32; 3]; nv];
    for f in 0..nfo {
        if !m.is_face_alive(FaceId(f as u32)) {
            continue;
        }
        for v in m.face_vertices(FaceId(f as u32)) {
            let acc = if bevel[f] { &mut soft } else { &mut hard };
            acc[v.index()] = add(acc[v.index()], newell[f]);
        }
    }
    let mut out = vec![[0.0f32; 3]; m.halfedge_slots()];
    for f in 0..nfo {
        if !m.is_face_alive(FaceId(f as u32)) {
            continue;
        }
        let fnrm = normalize(newell[f]);
        let hs: Vec<_> = m.face_halfedges(FaceId(f as u32)).collect();
        for h in hs {
            let v = m.from_vertex(h).index();
            out[h.index()] = if !bevel[f] {
                fnrm
            } else if hard[v] != [0.0; 3] {
                normalize(hard[v])
            } else {
                let s = normalize(soft[v]);
                if s == [0.0; 3] {
                    fnrm
                } else {
                    s
                }
            };
        }
    }
    m.discard_attr(AttrDomain::Vertex, NORMAL);
    m.add_attr(AttrDomain::Corner, NORMAL, AttrKind::Vec3);
    m.set_attr(AttrDomain::Corner, NORMAL, AttrData::Vec3(out))
        .expect("corner normal layer length");
}
