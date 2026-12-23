//! Rebuilding a mesh from a polygon soup that points back into a source
//! mesh, carrying every attribute layer, the skin weights and the marked
//! seams across.
//!
//! Ops that change topology in ways the in-place edit primitives do not
//! cover (triangulate, join triangles, separate, symmetrize, spin) describe
//! their result as a [`Soup`]: positions, polygons, and for every vertex,
//! corner and face where its data comes from in the source mesh. A source
//! is a slot, or a blend of two slots (a vertex on a cut edge). [`rebuild`]
//! runs the batch builder (its non-manifold policy applies) and fills the
//! layers from the sources.

use super::util::blend_weights;
use crate::attr::{AttrData, AttrLayers};
use crate::math::Point3;
use crate::mesh::{BuildReport, Mesh, NONE};

/// Where one element's data comes from: slot `a`, or `a` blended towards
/// `b` by `t` (integer layers take the nearer slot).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Src {
    pub a: u32,
    pub b: u32,
    pub t: f32,
}

impl Src {
    /// A copy of slot `a`.
    pub(crate) fn copy(a: u32) -> Src {
        Src { a, b: a, t: 0.0 }
    }
    /// `a` blended towards `b` by `t`.
    pub(crate) fn lerp(a: u32, b: u32, t: f32) -> Src {
        Src { a, b, t }
    }
    /// No source: layer defaults (zero; `material` -1 is not special here).
    pub(crate) const NONE: Src = Src {
        a: NONE,
        b: NONE,
        t: 0.0,
    };
    fn is_copy(&self) -> bool {
        self.a == self.b || self.t == 0.0
    }
}

/// A polygon soup referring back to a source mesh. Corner `c`'s outgoing
/// edge (to the next corner of its face) copies the edge of source
/// half-edge `cedge[c]` (for its seam flag), or is new (`NONE`).
#[derive(Clone, Debug, Default)]
pub(crate) struct Soup {
    pub pos: Vec<Point3>,
    pub vsrc: Vec<Src>,
    pub corners: Vec<u32>,
    pub csrc: Vec<Src>,
    pub cedge: Vec<u32>,
    pub offsets: Vec<u32>,
    pub fsrc: Vec<u32>,
}

impl Soup {
    pub(crate) fn with_capacity(nv: usize, nc: usize, nf: usize) -> Soup {
        let mut offsets = Vec::with_capacity(nf + 1);
        offsets.push(0);
        Soup {
            pos: Vec::with_capacity(nv),
            vsrc: Vec::with_capacity(nv),
            corners: Vec::with_capacity(nc),
            csrc: Vec::with_capacity(nc),
            cedge: Vec::with_capacity(nc),
            offsets,
            fsrc: Vec::with_capacity(nf),
        }
    }

    /// Adds a vertex; returns its soup index.
    pub(crate) fn vertex(&mut self, p: Point3, src: Src) -> u32 {
        self.pos.push(p);
        self.vsrc.push(src);
        (self.pos.len() - 1) as u32
    }

    /// Adds one corner of the face being built (close it with [`Soup::face`]).
    pub(crate) fn corner(&mut self, v: u32, src: Src, edge: u32) {
        self.corners.push(v);
        self.csrc.push(src);
        self.cedge.push(edge);
    }

    /// Closes the face made of the corners added since the last one.
    pub(crate) fn face(&mut self, fsrc: u32) {
        self.offsets.push(self.corners.len() as u32);
        self.fsrc.push(fsrc);
    }

    /// Faces so far.
    pub(crate) fn num_faces(&self) -> usize {
        self.fsrc.len()
    }

    /// Removes vertices no corner uses, keeping the order of the rest.
    /// Returns old soup vertex -> new (`NONE` if dropped).
    pub(crate) fn drop_unused_vertices(&mut self) -> Vec<u32> {
        let mut used = vec![false; self.pos.len()];
        for &c in &self.corners {
            used[c as usize] = true;
        }
        let mut map = vec![NONE; self.pos.len()];
        let mut n = 0usize;
        for i in 0..self.pos.len() {
            if used[i] {
                map[i] = n as u32;
                self.pos[n] = self.pos[i];
                self.vsrc[n] = self.vsrc[i];
                n += 1;
            }
        }
        self.pos.truncate(n);
        self.vsrc.truncate(n);
        for c in &mut self.corners {
            *c = map[*c as usize];
        }
        map
    }

    /// Drops the corners added since the last closed face.
    pub(crate) fn discard_open_face(&mut self) {
        let n = *self.offsets.last().expect("offsets start with 0") as usize;
        self.corners.truncate(n);
        self.csrc.truncate(n);
        self.cedge.truncate(n);
    }
}

fn layer_from(src: &AttrData, n: usize, at: impl Fn(usize) -> Src) -> AttrData {
    macro_rules! go {
        ($v:ident, $variant:ident, $mix:expr) => {{
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let s = at(i);
                out.push(if s.a == NONE {
                    Default::default()
                } else if s.is_copy() || s.b == NONE {
                    $v[s.a as usize]
                } else {
                    $mix($v[s.a as usize], $v[s.b as usize], s.t)
                });
            }
            AttrData::$variant(out)
        }};
    }
    use super::util::lerp;
    match src {
        AttrData::F32(v) => go!(v, F32, lerp),
        AttrData::Vec2(v) => go!(v, Vec2, lerp),
        AttrData::Vec3(v) => go!(v, Vec3, lerp),
        AttrData::Vec4(v) => go!(v, Vec4, lerp),
        AttrData::I32(v) => go!(v, I32, |a, b, t: f32| if t < 0.5 { a } else { b }),
    }
}

fn layers_from(l: &AttrLayers, n: usize, at: impl Fn(usize) -> Src + Copy) -> AttrLayers {
    AttrLayers {
        layers: l
            .layers
            .iter()
            .map(|(name, d)| (name.clone(), layer_from(d, n, at).into()))
            .collect(),
    }
}

/// Builds the soup into a mesh (the batch builder's repair policy applies:
/// see [`Mesh::from_polygons`]) and fills its vertex, corner and face
/// layers, skin weights, seams and sharp edges from `src` through the soup's sources.
/// The report's maps index the soup (vertices, corners, faces).
pub(crate) fn rebuild(src: &Mesh, soup: &Soup) -> (Mesh, BuildReport) {
    let (mut out, rep) = Mesh::from_flat_polygons(&soup.pos, &soup.corners, &soup.offsets)
        .expect("soup indices and positions are valid");
    let vs = |i: usize| soup.vsrc[rep.vertex_origin[i] as usize];
    let cs = |i: usize| {
        let c = rep.corner_origin[i];
        if c == NONE {
            Src::NONE
        } else {
            soup.csrc[c as usize]
        }
    };
    let fs = |i: usize| Src::copy(soup.fsrc[rep.face_origin[i] as usize]);
    out.vattrs = layers_from(&src.vattrs, out.vertex_slots(), vs);
    out.cattrs = layers_from(&src.cattrs, out.halfedge_slots(), cs);
    out.fattrs = layers_from(&src.fattrs, out.face_slots(), fs);
    if let Some(w) = &src.weights {
        let mut nw = crate::skin::SkinWeights::new(0);
        for i in 0..out.vertex_slots() {
            let s = vs(i);
            let r = if s.a == NONE {
                nw.push(&[])
            } else if s.is_copy() || s.b == NONE {
                nw.push(w.get(s.a as usize))
            } else {
                let (infl, k) = blend_weights(w, &[(s.a, 1.0 - s.t), (s.b, s.t)]);
                nw.push(&infl[..k as usize])
            };
            debug_assert!(r.is_ok());
        }
        out.weights = Some(nw.into());
    }
    if src.has_seams() {
        let ne = out.halfedge_slots() / 2;
        let mut seams = vec![false; ne];
        let mut any = false;
        for (e, s) in seams.iter_mut().enumerate() {
            for h in [2 * e, 2 * e + 1] {
                let c = rep.corner_origin[h];
                if c == NONE {
                    continue;
                }
                let se = soup.cedge[c as usize];
                if se != NONE && src.seam_raw(se as usize / 2) {
                    *s = true;
                    any = true;
                }
            }
        }
        if any {
            out.seams = seams.into();
        }
    }
    // Sharp edges, the same way.
    if src.has_sharp() {
        for e in 0..out.halfedge_slots() / 2 {
            for h in [2 * e, 2 * e + 1] {
                let c = rep.corner_origin[h];
                if c == NONE {
                    continue;
                }
                let se = soup.cedge[c as usize];
                if se != NONE && src.sharp_raw(se as usize / 2) {
                    out.set_sharp_raw(e, true);
                }
            }
        }
    }
    (out, rep)
}

/// The soup of `mesh` as it is: every live vertex, every live face with
/// its corners, all sources copies. Ops push this and then edit it.
pub(crate) fn soup_of(mesh: &Mesh, keep_face: impl Fn(u32) -> bool) -> (Soup, Vec<u32>) {
    let mut soup = Soup::with_capacity(mesh.num_vertices(), mesh.num_halfedges(), mesh.num_faces());
    let mut vid = vec![NONE; mesh.vertex_slots()];
    for v in mesh.vertices() {
        vid[v.index()] = soup.vertex(mesh.pos[v.index()], Src::copy(v.raw()));
    }
    for f in mesh.faces() {
        if !keep_face(f.raw()) {
            continue;
        }
        for h in mesh.face_halfedges(f) {
            let v = mesh.he[h.index()].from;
            soup.corner(vid[v as usize], Src::copy(h.raw()), h.raw());
        }
        soup.face(f.raw());
    }
    (soup, vid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::{AttrDomain, AttrKind};

    #[test]
    fn round_trip_keeps_layers_weights_and_seams() {
        let mut m = Mesh::grid(3, 2, 1.0, 1.0);
        m.add_attr(AttrDomain::Face, "material", AttrKind::I32);
        if let Some(AttrData::I32(v)) = m.attr_mut(AttrDomain::Face, "material") {
            for (i, x) in v.iter_mut().enumerate() {
                *x = i as i32;
            }
        }
        let mut w = crate::skin::SkinWeights::new(m.vertex_slots());
        w.set(
            5,
            &[crate::skin::Influence {
                bone: 2,
                weight: 1.0,
            }],
        )
        .unwrap();
        m.set_skin_weights(w).unwrap();
        let e = m.edges().nth(3).unwrap();
        m.set_seam(e, true);
        let (soup, _) = soup_of(&m, |_| true);
        let (out, rep) = rebuild(&m, &soup);
        assert!(rep.is_clean());
        out.validate().unwrap();
        assert_eq!(out.num_faces(), m.num_faces());
        assert_eq!(out.attr(AttrDomain::Face, "material"), m.attr(AttrDomain::Face, "material"));
        assert_eq!(out.attr(AttrDomain::Corner, "uv0").map(|d| d.len()), Some(out.halfedge_slots()));
        assert_eq!(out.skin_weights().unwrap().get(5)[0].bone, 2);
        assert_eq!(out.num_seams(), 1);
        let (a, b) = m.edge_vertices(e);
        let h = out.find_halfedge(a, b).unwrap();
        assert!(out.is_seam(h.edge()));
    }

    #[test]
    fn lerp_sources_blend_vertex_layers() {
        let mut m = Mesh::grid(1, 1, 1.0, 1.0);
        m.add_attr(AttrDomain::Vertex, "w", AttrKind::F32);
        if let Some(AttrData::F32(v)) = m.attr_mut(AttrDomain::Vertex, "w") {
            v.copy_from_slice(&[0.0, 1.0, 2.0, 3.0]);
        }
        let mut s = Soup::with_capacity(3, 3, 1);
        let a = s.vertex([0.0; 3], Src::copy(0));
        let b = s.vertex([1.0, 0.0, 0.0], Src::lerp(0, 3, 0.25));
        let c = s.vertex([0.0, 1.0, 0.0], Src::copy(2));
        for v in [a, b, c] {
            s.corner(v, Src::NONE, NONE);
        }
        s.face(0);
        let (out, _) = rebuild(&m, &s);
        let d = out.attr(AttrDomain::Vertex, "w").unwrap().as_f32().unwrap();
        assert_eq!(d, &[0.0, 0.75, 2.0]);
    }
}
