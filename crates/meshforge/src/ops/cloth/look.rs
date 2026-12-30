//! The look of a simulated cloth: what it gets after the simulation, for
//! rendering and export. The simulation itself is untouched (it runs on the
//! thin surface); this only builds the output mesh from its result:
//!
//! 1. optional Catmull-Clark subdivision ([`subdivide_catmull_clark`]; open
//!    borders are kept as creases, so the hem stays where the cloth was),
//! 2. thickness ([`solidify`] with rim quads along every border, so the
//!    sheet is a closed slab with a visible edge),
//! 3. shading normals ([`LookNormals`]): by default smooth across the whole
//!    cloth (each shell takes the subdivided surface's vertex normals, the
//!    inner one reversed) and flat on the rims; or hard wherever faces meet
//!    at more than an angle ([`corner_normals`], like `export_glb`'s `auto`).
//!
//! The order is subdivide, then solidify: the shell offset is taken from the
//! smooth surface and the rims stay square. The same pipeline as a modifier
//! stack is [`ClothLook::modifiers`] (what `cloth_simulate`'s `look` adds).
//!
//! **Frames.** The output topology depends only on the input topology, so
//! every frame of an animation ([`look_frames`]) has the same vertices and
//! faces in the same order: they can be written as glTF morph targets
//! ([`look_frames_glb`], feature `face`) or as one mesh per frame.

use crate::attr::{AttrData, AttrDomain, AttrKind, NORMAL, TANGENT};
use crate::math::Point3;
use crate::mesh::Mesh;
use crate::modifiers::{
    predict_solidify_faces, solidify_with, ModifierKind, SolidifyOptions, SHELL_SOURCE,
};
use crate::ops::{corner_normals, subdivide_catmull_clark, NormalMode};
use crate::MAX_COORDINATE;

/// Most subdivision levels of a cloth look (each one multiplies the faces by 4).
pub const MAX_LOOK_LEVELS: u32 = 3;

/// The output pipeline of a simulated cloth; see the module docs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClothLook {
    /// Wall thickness in metres (0: a single surface, no rims).
    pub thickness: f32,
    /// Shell placement in `[-1, 1]`: 0 (default) is centred on the simulated
    /// surface, -1 grows against the face normals, 1 along them.
    pub offset: f32,
    /// Catmull-Clark levels before the thickness, `0..=MAX_LOOK_LEVELS`.
    pub subdivide: u32,
    /// Shading normals written as a corner `normal` layer.
    pub normals: LookNormals,
}

/// The shading normals of a cloth look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LookNormals {
    /// No normal layer (an exporter computes its own).
    None,
    /// Smooth across the cloth, flat on the rims (default): every shell
    /// corner takes its vertex's normal on the subdivided surface (reversed
    /// on the inner shell), every rim corner its rim face's normal. Folds
    /// stay smooth however sharp they are.
    SmoothShells,
    /// Hard where faces meet at more than this many degrees, smooth
    /// elsewhere ([`corner_normals`] `Auto`; `export_glb`'s `auto` at 30).
    Auto(f32),
}

impl Default for ClothLook {
    fn default() -> Self {
        ClothLook {
            thickness: 0.003,
            offset: 0.0,
            subdivide: 1,
            normals: LookNormals::SmoothShells,
        }
    }
}

/// Why a cloth look was refused.
#[derive(Clone, Debug, PartialEq)]
pub enum LookError {
    /// An option is out of range: (field, why).
    BadOption(&'static str, String),
    /// A frame's position count is not the mesh's vertex slot count.
    FrameSize {
        /// Frame index.
        frame: usize,
        /// Positions given.
        got: usize,
        /// Vertex slots of the mesh.
        want: usize,
    },
    /// The thickness step failed (a bug; nothing changed).
    Internal(String),
}

impl std::fmt::Display for LookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LookError::BadOption(k, why) => write!(f, "cloth look {k} {why}"),
            LookError::FrameSize { frame, got, want } => write!(
                f,
                "cloth look frame {frame} has {got} positions, the mesh has {want} vertex slots"
            ),
            LookError::Internal(e) => write!(f, "cloth look failed: {e}"),
        }
    }
}

impl std::error::Error for LookError {}

impl ClothLook {
    /// Checks the options.
    pub fn validate(&self) -> Result<(), LookError> {
        if !(self.thickness.is_finite() && (0.0..=MAX_COORDINATE).contains(&self.thickness)) {
            return Err(LookError::BadOption(
                "thickness",
                format!("must be in 0..={MAX_COORDINATE}, got {}", self.thickness),
            ));
        }
        if !(self.offset.is_finite() && (-1.0..=1.0).contains(&self.offset)) {
            return Err(LookError::BadOption(
                "offset",
                format!("must be in -1..=1, got {}", self.offset),
            ));
        }
        if self.subdivide > MAX_LOOK_LEVELS {
            return Err(LookError::BadOption(
                "subdivide",
                format!("must be in 0..={MAX_LOOK_LEVELS}, got {}", self.subdivide),
            ));
        }
        if let LookNormals::Auto(a) = self.normals {
            if !(a.is_finite() && (0.0..=180.0).contains(&a)) {
                return Err(LookError::BadOption(
                    "normals",
                    format!("must be in 0..=180, got {a}"),
                ));
            }
        }
        Ok(())
    }

    /// Faces of the output for an input with `faces` faces, `corners` face
    /// corners and `boundary_edges` border edges.
    pub fn predict_faces(&self, faces: usize, corners: usize, boundary_edges: usize) -> usize {
        let (mut f, mut b) = (faces, boundary_edges);
        if self.subdivide > 0 {
            let k = 1usize << (2 * (self.subdivide - 1));
            f = corners.saturating_mul(k);
            b = b.saturating_mul(1 << self.subdivide);
        }
        if self.thickness > 0.0 {
            f = predict_solidify_faces(f, b, true);
        }
        f
    }

    /// The pipeline as modifier stack entries (subdivide, then solidify):
    /// the same ops, evaluated non-destructively. Shading normals are not a
    /// modifier; `export_glb`'s default `auto` normals (30°) shade the
    /// stack's result like [`LookNormals::Auto`]`(30.0)`.
    pub fn modifiers(&self) -> Vec<ModifierKind> {
        let mut out = Vec::with_capacity(2);
        if self.subdivide > 0 {
            out.push(ModifierKind::Subdivide {
                levels: self.subdivide,
            });
        }
        if self.thickness > 0.0 {
            out.push(ModifierKind::Solidify {
                thickness: self.thickness,
                offset: self.offset,
                even_thickness: false,
                fill_rim: true,
            });
        }
        out
    }
}

/// The look of `mesh` (a simulated cloth): subdivided, given thickness and
/// shading normals (a corner `normal` layer), as a new mesh. See the module
/// docs.
pub fn apply_look(mesh: &Mesh, look: &ClothLook) -> Result<Mesh, LookError> {
    look.validate()?;
    let mut m = mesh.clone();
    apply_in_place(&mut m, look)?;
    Ok(m)
}

fn apply_in_place(m: &mut Mesh, look: &ClothLook) -> Result<(), LookError> {
    // Normals and tangents of the thin surface would be carried (and be
    // wrong) on the slab.
    for d in [AttrDomain::Corner, AttrDomain::Vertex] {
        m.remove_attr(d, NORMAL);
        m.remove_attr(d, TANGENT);
    }
    if m.has_garbage() {
        m.compact();
    }
    if look.subdivide > 0 {
        subdivide_catmull_clark(m, look.subdivide);
    }
    // The surface's vertex normals: solidify offsets along them and the
    // smooth shells are shaded with them, so they are computed once.
    let need = look.normals == LookNormals::SmoothShells || look.thickness > 0.0;
    let vn = need.then(|| m.vertex_normals());
    let nf = m.face_slots();
    let mut source: Vec<u32> = Vec::new();
    let smooth = if look.thickness > 0.0 {
        let o = SolidifyOptions {
            thickness: look.thickness,
            offset: look.offset,
            even_thickness: false,
            fill_rim: true,
        };
        let keep = (look.normals == LookNormals::SmoothShells)
            .then(|| vn.clone())
            .flatten();
        solidify_with(m, &o, vn, Some(&mut source))
            .map_err(|e| LookError::Internal(e.to_string()))?;
        keep
    } else {
        vn.filter(|_| look.normals == LookNormals::SmoothShells)
    };
    let n = match (look.normals, smooth) {
        (LookNormals::None, _) => return Ok(()),
        (LookNormals::Auto(a), _) => corner_normals(m, NormalMode::Auto { angle_deg: a }),
        (LookNormals::SmoothShells, Some(vn)) => smooth_shell_normals(m, &vn, &source, nf),
        (LookNormals::SmoothShells, None) => unreachable!("computed above"),
    };
    m.add_attr(AttrDomain::Corner, NORMAL, AttrKind::Vec3);
    m.set_attr(AttrDomain::Corner, NORMAL, AttrData::Vec3(n))
        .map_err(|_| LookError::Internal("normal layer size".into()))?;
    Ok(())
}

/// Corner normals of a solidified surface (or the surface itself when
/// nothing was added, `source` empty): `vn` are the surface's vertex
/// normals and `nf` its face slots before solidify (no tombstones).
/// Solidify keeps the input faces (outer shell) first, then one inner face
/// per input face, then the rims; `source` maps each output vertex to its
/// surface vertex ([`SHELL_SOURCE`] set on the inner shell), which also
/// covers vertices the builder split. Shell corners take their surface
/// vertex's normal (reversed inside); rim corners their face's normal.
fn smooth_shell_normals(
    m: &Mesh,
    vn: &[crate::math::Vec3],
    source: &[u32],
    nf: usize,
) -> Vec<crate::math::Vec3> {
    let inner_end = 2 * nf as u32;
    let mut out = vec![[0.0f32; 3]; m.halfedge_slots()];
    crate::ops::util::fill(&mut out, |h| {
        let x = &m.he[h];
        if x.face == crate::mesh::NONE || x.from >= crate::mesh::DEAD {
            [0.0; 3]
        } else if x.face >= inner_end {
            m.face_normal(crate::FaceId(x.face))
        } else {
            match source.get(x.from as usize) {
                None => vn[x.from as usize],
                Some(&s) if s & SHELL_SOURCE == 0 => vn[s as usize],
                Some(&s) => {
                    let n = vn[(s & !SHELL_SOURCE) as usize];
                    [-n[0], -n[1], -n[2]]
                }
            }
        }
    });
    out
}

/// The look of each frame of an animated cloth: `frames[k]` are the
/// positions of frame `k` by vertex slot of `base` (as
/// [`ClothSim::positions`](super::ClothSim::positions) gives them). Every
/// output mesh has the same topology, in the same order.
pub fn look_frames(
    base: &Mesh,
    frames: &[&[Point3]],
    look: &ClothLook,
) -> Result<Vec<Mesh>, LookError> {
    look.validate()?;
    let want = base.vertex_slots();
    let mut out = Vec::with_capacity(frames.len());
    for (k, p) in frames.iter().enumerate() {
        if p.len() != want {
            return Err(LookError::FrameSize {
                frame: k,
                got: p.len(),
                want,
            });
        }
        let mut m = base.clone();
        m.positions_mut().copy_from_slice(p);
        apply_in_place(&mut m, look)?;
        out.push(m);
    }
    Ok(out)
}

/// Writes the frames of [`look_frames`] as one binary glTF: frame 0 is the
/// mesh, every later frame a morph target (position and normal deltas).
/// Every frame is cut into triangles the way frame 0 is, with smooth vertex
/// normals, so the file's vertices are the same in every frame; `uv0` is
/// kept. Target `k - 1` is frame `k`; a player steps the weights (no
/// animation clip is written: the exporter has no morph-weight channel yet).
#[cfg(all(feature = "gltf", feature = "face"))]
pub fn look_frames_glb(name: &str, frames: &[Mesh]) -> Result<Vec<u8>, crate::io::gltf::GltfError> {
    use crate::attr::UV0;
    use crate::io::gltf::{
        export_glb_with, read_primitive, write_primitive, ExportNormals, ExportOptions, GltfError,
        RawTargetChannel,
    };
    use crate::scene::Scene;
    let Some(first) = frames.first() else {
        return Err(GltfError::Invalid("no frames".into()));
    };
    let tri = first.triangulate();
    let tris: Vec<[u32; 3]> = tri
        .iter()
        .map(|t| t.map(|h| first.from_vertex(h).0))
        .collect();
    let uv_of = |m: &Mesh| {
        m.attr(AttrDomain::Corner, UV0)
            .and_then(|a| a.as_vec2())
            .map(|u| u.to_vec())
    };
    // One frame as a triangle mesh with frame 0's cut and vertex normals.
    let tri_mesh = |m: &Mesh| -> Result<Mesh, GltfError> {
        if m.vertex_slots() != first.vertex_slots() || m.he.len() != first.he.len() {
            return Err(GltfError::Invalid(
                "frames differ in topology; build them with look_frames".into(),
            ));
        }
        let (mut t, report) = Mesh::from_polygons_with_report(m.positions(), &tris)
            .map_err(|e| GltfError::Invalid(format!("frame triangles: {e:?}")))?;
        if let Some(uv) = uv_of(m) {
            let mut out = vec![[0.0f32; 2]; t.he.len()];
            // By corner: where the builder copied a vertex, a corner's
            // vertex is not the one in `m`.
            for (o, &c) in out.iter_mut().zip(&report.corner_origin) {
                if c != u32::MAX {
                    *o = uv[tri[c as usize / 3][c as usize % 3].index()];
                }
            }
            t.add_attr(AttrDomain::Corner, UV0, AttrKind::Vec2);
            t.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(out))
                .map_err(|_| GltfError::Invalid("uv layer size".into()))?;
        }
        let n = t.vertex_normals();
        t.add_attr(AttrDomain::Vertex, NORMAL, AttrKind::Vec3);
        t.set_attr(AttrDomain::Vertex, NORMAL, AttrData::Vec3(n))
            .map_err(|_| GltfError::Invalid("normal layer size".into()))?;
        Ok(t)
    };
    let opts = ExportOptions {
        normals: ExportNormals::Keep,
        ..Default::default()
    };
    let glb_of = |m: &Mesh| export_glb_with(&Scene::from_mesh(name, tri_mesh(m)?), &opts);
    let bytes0 = glb_of(first)?;
    let mut raw0 = read_primitive(&bytes0, 0, 0)?;
    let dense = |raw: &crate::io::gltf::RawPrimitive, a: &str| -> Vec<[f32; 3]> {
        raw.attribute(a)
            .unwrap_or_default()
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect()
    };
    let delta = |a: &[[f32; 3]], b: &[[f32; 3]]| -> Vec<[f32; 3]> {
        a.iter()
            .zip(b)
            .map(|(x, y)| [x[0] - y[0], x[1] - y[1], x[2] - y[2]])
            .collect()
    };
    let (p0, n0) = (dense(&raw0, "POSITION"), dense(&raw0, "NORMAL"));
    for m in &frames[1..] {
        let raw = read_primitive(&glb_of(m)?, 0, 0)?;
        if raw.indices != raw0.indices || raw.vertex_count() != raw0.vertex_count() {
            return Err(GltfError::Invalid(
                "frames differ in topology; build them with look_frames".into(),
            ));
        }
        let mut chans = vec![RawTargetChannel {
            name: "POSITION".into(),
            deltas: crate::face::SparseDeltas::from_dense(&delta(&dense(&raw, "POSITION"), &p0)),
        }];
        if !n0.is_empty() {
            chans.push(RawTargetChannel {
                name: "NORMAL".into(),
                deltas: crate::face::SparseDeltas::from_dense(&delta(&dense(&raw, "NORMAL"), &n0)),
            });
        }
        chans.sort_by(|a, b| a.name.cmp(&b.name));
        raw0.targets.push(chans);
    }
    write_primitive(&bytes0, 0, 0, &raw0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::self_intersections;

    fn wavy_grid() -> Mesh {
        let mut m = Mesh::grid(12, 12, 1.0, 1.0);
        for p in m.positions_mut() {
            p[2] = 0.05 * (p[0] * 9.0).sin();
        }
        m
    }

    /// A vertex on the border twice (two quads meeting at a corner): the
    /// builder splits it in the solidified mesh, and the shell normals follow
    /// each copy back to its surface vertex (it panicked before).
    #[test]
    fn bow_tie_vertex_keeps_its_shell_normals() {
        let mut m = Mesh::grid(2, 2, 1.0, 1.0);
        for f in [0u32, 3] {
            m.delete_face(crate::FaceId(f), true).unwrap();
        }
        for look in [
            ClothLook::default(),
            ClothLook {
                subdivide: 0,
                ..ClothLook::default()
            },
        ] {
            let out = apply_look(&m, &look).unwrap();
            out.validate().unwrap();
            let Some(AttrData::Vec3(n)) = out.attr(AttrDomain::Corner, NORMAL) else {
                panic!("corner normals");
            };
            // The bow tie is flat (z = 0): outer shell corners face +z or -z
            // all alike, inner ones the other way, rims sideways.
            let mut up = Vec::new();
            for f in out.faces() {
                for h in out.face_halfedges(f) {
                    up.push(n[h.index()][2]);
                }
            }
            // Shell corners are unit +-z, rim corners have z = 0.
            assert!(up.iter().all(|&z| (z.abs() - 1.0).abs() < 1e-5 || z.abs() < 1e-5));
            let ups = up.iter().filter(|&&z| z > 0.5).count();
            let downs = up.iter().filter(|&&z| z < -0.5).count();
            assert_eq!(ups, downs, "outer and inner shells mirror each other");
            assert!(ups > 0);
        }
    }

    /// A closed pillow of two quads, cut into triangles along the same
    /// diagonal: the builder copies vertices there, and their corners keep
    /// their UVs.
    #[cfg(all(feature = "gltf", feature = "face"))]
    #[test]
    fn frames_keep_the_uvs_of_a_pillow() {
        use crate::attr::UV0;
        let pos = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.1], [1.0, 1.0, 0.0], [0.0, 1.0, 0.1]];
        let mut m = Mesh::from_polygons(&pos, &[[0u32, 1, 2, 3], [0, 3, 2, 1]]).unwrap();
        let mut uv = vec![[0.0f32; 2]; m.he.len()];
        for f in m.faces() {
            for h in m.face_halfedges(f) {
                let p = m.position(m.from_vertex(h));
                uv[h.index()] = [0.1 + 0.3 * p[0] + 0.5 * f.index() as f32, 0.2 + 0.6 * p[1]];
            }
        }
        m.set_attr(AttrDomain::Corner, UV0, AttrData::Vec2(uv)).unwrap();
        let look = ClothLook {
            thickness: 0.0,
            subdivide: 0,
            ..ClothLook::default()
        };
        let moved: Vec<Point3> = pos.iter().map(|p| [p[0], p[1], p[2] * 2.0]).collect();
        let frames = look_frames(&m, &[&pos, &moved], &look).unwrap();
        let glb = look_frames_glb("pillow", &frames).unwrap();
        let raw = crate::io::gltf::read_primitive(&glb, 0, 0).unwrap();
        assert_eq!(raw.indices.len(), 12);
        let (p, t) = (
            raw.attribute("POSITION").unwrap(),
            raw.attribute("TEXCOORD_0").unwrap(),
        );
        for (k, &i) in raw.indices.iter().enumerate() {
            let (i, f) = (i as usize, k / 6);
            let want = [0.1 + 0.3 * p[3 * i] + 0.5 * f as f32, 0.2 + 0.6 * p[3 * i + 1]];
            assert_eq!([t[2 * i], t[2 * i + 1]], want, "corner {k}");
        }
    }

    #[test]
    fn slab_is_closed_with_rims_and_predicted() {
        let m = wavy_grid();
        let look = ClothLook::default();
        let nb = m.boundary_loops()[0].len();
        let corners: usize = m.faces().map(|f| m.face_vertices(f).count()).sum();
        let out = apply_look(&m, &look).unwrap();
        out.validate().unwrap();
        assert!(out.boundary_loops().is_empty(), "rims close the slab");
        assert_eq!(
            out.num_faces(),
            look.predict_faces(m.num_faces(), corners, nb)
        );
        assert_eq!(out.num_faces(), 2 * 4 * 144 + 2 * nb);
        // The thickness is centred: the slab spans +-thickness/2 about the
        // surface (without subdivision, which rounds the crests a little).
        let flat = apply_look(
            &m,
            &ClothLook {
                subdivide: 0,
                ..look
            },
        )
        .unwrap();
        let bb = flat.bounding_box().unwrap();
        let bb0 = m.bounding_box().unwrap();
        assert!(
            (bb.max[2] - bb0.max[2] - 0.0015).abs() < 1e-4,
            "{bb:?} {bb0:?}"
        );
        // Normals: smooth on the shells, hard at the rims.
        let n = out
            .attr(AttrDomain::Corner, NORMAL)
            .and_then(|a| a.as_vec3())
            .unwrap();
        let mut hard = 0;
        for f in out.faces() {
            let fnrm = out.face_normal(f);
            for h in out.face_halfedges(f) {
                let c = n[h.index()];
                assert!((crate::math::length(c) - 1.0).abs() < 1e-4);
                if crate::math::dot(c, fnrm) > 0.9999 {
                    hard += 1;
                }
            }
        }
        // Rim quads (4 corners each) are flat-shaded.
        assert!(hard >= 4 * 2 * nb, "{hard}");
        // Shells are smooth: all corners of a vertex agree, and each inner
        // vertex has its outer twin's normal reversed.
        let mut at = vec![None::<[f32; 3]>; out.vertex_slots()];
        for f in out.faces().filter(|f| f.index() < 2 * 4 * 144) {
            for h in out.face_halfedges(f) {
                let v = out.from_vertex(h).index();
                let c = n[h.index()];
                match at[v] {
                    None => at[v] = Some(c),
                    Some(p) => assert!(crate::math::dot(p, c) > 0.99999, "vertex {v}"),
                }
            }
        }
        let nsub = out.vertex_slots() / 2;
        for v in 0..nsub {
            let (a, b) = (at[v].unwrap(), at[v + nsub].unwrap());
            assert!(crate::math::dot(a, b) < -0.99999, "twin {v}");
        }
        // Auto(30) agrees on this gentle sheet except at the rims.
        let auto = apply_look(
            &m,
            &ClothLook {
                normals: LookNormals::Auto(30.0),
                ..look
            },
        )
        .unwrap();
        let na = auto
            .attr(AttrDomain::Corner, NORMAL)
            .and_then(|a| a.as_vec3())
            .unwrap();
        for f in out.faces().filter(|f| f.index() < 2 * 4 * 144) {
            for h in out.face_halfedges(f) {
                assert!(
                    crate::math::dot(n[h.index()], na[h.index()]) > 0.99,
                    "corner {h:?}"
                );
            }
        }
    }

    #[test]
    fn options_pass_through_and_refuse() {
        let m = wavy_grid();
        let none = ClothLook {
            thickness: 0.0,
            subdivide: 0,
            normals: LookNormals::None,
            ..Default::default()
        };
        let out = apply_look(&m, &none).unwrap();
        assert_eq!(out.num_faces(), m.num_faces());
        assert_eq!(out.positions(), m.positions());
        assert!(none.modifiers().is_empty());
        for bad in [
            ClothLook {
                thickness: -1.0,
                ..Default::default()
            },
            ClothLook {
                thickness: f32::NAN,
                ..Default::default()
            },
            ClothLook {
                offset: 2.0,
                ..Default::default()
            },
            ClothLook {
                subdivide: 4,
                ..Default::default()
            },
            ClothLook {
                normals: LookNormals::Auto(200.0),
                ..Default::default()
            },
        ] {
            assert!(
                matches!(apply_look(&m, &bad), Err(LookError::BadOption(..))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn modifier_stack_gives_the_same_geometry() {
        use crate::modifiers::{ModifierEntry, ModifierStack};
        let m = wavy_grid();
        let look = ClothLook::default();
        let st = ModifierStack::from_entries(
            look.modifiers()
                .into_iter()
                .map(ModifierEntry::new)
                .collect(),
        );
        let ev = st.evaluate(&m);
        let ours = apply_look(&m, &look).unwrap();
        assert_eq!(ev.mesh.num_faces(), ours.num_faces());
        assert_eq!(ev.mesh.positions(), ours.positions());
    }

    #[test]
    fn frames_share_topology() {
        let m = wavy_grid();
        let mut p1 = m.positions().to_vec();
        for p in &mut p1 {
            p[2] -= 0.1 * p[0] * p[0];
        }
        let fr: [&[Point3]; 2] = [m.positions(), &p1];
        let out = look_frames(&m, &fr, &ClothLook::default()).unwrap();
        assert_eq!(out.len(), 2);
        let topo = |x: &Mesh| -> Vec<Vec<u32>> {
            x.faces()
                .map(|f| x.face_vertices(f).map(|v| v.0).collect())
                .collect()
        };
        assert_eq!(topo(&out[0]), topo(&out[1]));
        assert_ne!(out[0].positions(), out[1].positions());
        assert_eq!(out[0], apply_look(&m, &ClothLook::default()).unwrap());
        let short = [&p1[..3]];
        assert!(matches!(
            look_frames(&m, &short, &ClothLook::default()),
            Err(LookError::FrameSize {
                frame: 0,
                got: 3,
                ..
            })
        ));
    }

    #[test]
    fn thickness_adds_no_self_intersections_on_a_fold() {
        // A sheet folded over itself with a 1 cm gap: a 3 mm slab stays clear.
        let mut m = Mesh::grid(20, 4, 2.0, 0.4);
        for p in m.positions_mut() {
            let x = p[0];
            if x > 0.0 {
                let a = x / 0.005;
                let r = 0.005;
                if a < std::f32::consts::PI {
                    *p = [r * a.sin(), p[1], r - r * a.cos()];
                } else {
                    *p = [-(x - r * std::f32::consts::PI), p[1], 2.0 * r];
                }
            }
        }
        let before = self_intersections(&m, usize::MAX).count;
        let out = apply_look(
            &m,
            &ClothLook {
                subdivide: 0,
                ..Default::default()
            },
        )
        .unwrap();
        let after = self_intersections(&out, usize::MAX).count;
        assert_eq!((before, after), (0, 0));
    }

    #[cfg(all(feature = "gltf", feature = "face"))]
    #[test]
    fn frames_export_as_morph_targets() {
        use crate::io::gltf::read_primitive;
        let m = wavy_grid();
        let mut p1 = m.positions().to_vec();
        for p in &mut p1 {
            p[2] += 0.2;
        }
        // Frame 2 bends and shears the sheet, so its own cut into triangles
        // would differ from frame 0's.
        let mut p2 = m.positions().to_vec();
        for p in &mut p2 {
            p[2] -= 0.3 * p[0] * p[0];
            p[0] += 0.4 * p[1];
        }
        let fr: [&[Point3]; 3] = [m.positions(), &p1, &p2];
        let meshes = look_frames(&m, &fr, &ClothLook::default()).unwrap();
        let glb = look_frames_glb("cloth", &meshes).unwrap();
        let raw = read_primitive(&glb, 0, 0).unwrap();
        assert_eq!(raw.targets.len(), 2);
        assert!(raw.attribute("TEXCOORD_0").is_some());
        let tri = meshes[0].triangulate().len();
        assert_eq!(raw.indices.len(), 3 * tri);
        let pos = raw.targets[0]
            .iter()
            .find(|c| c.name == "POSITION")
            .unwrap();
        assert_eq!(pos.deltas.indices.len(), raw.vertex_count());
        assert!(pos
            .deltas
            .values
            .iter()
            .all(|d| (d[2] - 0.2).abs() < 1e-5 && d[0].abs() < 1e-6));
        // Every vertex moves up 0.2 in frame 1, so the target's accessor
        // bounds are the deltas' own (no zero delta is implied): z in
        // [0.2, 0.2], not [0, 0.2] (glTF validators flag that).
        let jl = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let doc: serde_json::Value = serde_json::from_slice(&glb[20..20 + jl]).unwrap();
        let acc = |t: usize| {
            let a = doc["meshes"][0]["primitives"][0]["targets"][t]["POSITION"]
                .as_u64()
                .unwrap() as usize;
            let b = |k: &str| -> Vec<f64> {
                doc["accessors"][a][k]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_f64().unwrap())
                    .collect()
            };
            (b("min"), b("max"))
        };
        let (lo, hi) = acc(0);
        assert!((lo[2] - 0.2).abs() < 1e-5 && (hi[2] - 0.2).abs() < 1e-5, "{lo:?} {hi:?}");
        // Frame 2 leaves the x = 0 column's z alone but moves every vertex
        // with y != 0 sideways; its bounds hold every delta.
        let (lo2, hi2) = acc(1);
        let d2 = &raw.targets[1].iter().find(|c| c.name == "POSITION").unwrap().deltas;
        for v in &d2.values {
            for k in 0..3 {
                assert!(lo2[k] <= v[k] as f64 + 1e-6 && v[k] as f64 <= hi2[k] + 1e-6);
            }
        }
        if d2.indices.len() < raw.vertex_count() {
            assert!((0..3).all(|k| lo2[k] <= 0.0 && hi2[k] >= 0.0), "a zero delta is implied");
        }
    }
}
