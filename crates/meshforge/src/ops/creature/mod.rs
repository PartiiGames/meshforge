//! Four-legged animals: one smooth skinned body from a short description.
//!
//! [`animal`] turns an [`AnimalSpec`] (species, dials, colours) into a
//! finished character: a closed skin with seated eyeballs, one material with
//! one baked texture, a skeleton named by joint role, skin weights, an
//! `idle` and a `walk` clip, and a far version with a quarter of the
//! triangles that shares the texture and the skeleton.
//!
//! The body is modelled as a signed distance field (tapered sweeps and
//! ellipsoids joined by smooth unions), so every mix of dials gives one
//! closed surface. It is extracted on a grid, simplified with more detail
//! kept on the face, put back onto the exact surface and shaded with the
//! field's own normals.
//!
//! The same build, spec and seed give the same bytes. A later version may
//! draw the same spec differently.
//!
//! Joint roles follow the shared "joint roles for four-legged animals" 1.0:
//! a dog's front "knee" is its `wrist`, its hock is its `ankle`.

mod coat;
mod field;
mod gait;
mod layout;
mod spec;
#[cfg(test)]
mod tests;

pub use spec::{parse_hex_color, AnimalSpec, CoatPattern, EarShape, Species, ANIMAL_SPEC_VERSION};

use crate::anim::Action;
use crate::attr::{AttrData, AttrDomain, UV0};
use crate::io::png_encode::{encode, PngColor};
use crate::math::{add, dot, normalize, scale, sub, Vec3};
use crate::mesh::Mesh;
use crate::ops::{decimate, set_custom_normals, DecimateOptions, DecimateTarget, ShapeError};
use crate::skin::{Bone, Influence, SkinWeights, Skeleton};
use crate::uv::{unwrap, UnwrapOptions};
use crate::weights::{auto_weights_with, AutoWeightsOptions, JointRole, TriMeshRef};
use field::map_n;
use layout::Layout;

/// Version of the joint-role list the skeleton follows.
pub const ROLES_VERSION: &str = "1.0";
/// Triangles of the near version, at most.
pub const NEAR_TRIANGLES: usize = 8000;
/// Triangles of the far version, at most.
pub const FAR_TRIANGLES: usize = 2000;
/// Texture width and height.
pub const TEXTURE_PX: u32 = 1024;

/// A built animal, standing on y = 0 at the origin, facing +Z, in metres.
#[derive(Clone, Debug)]
pub struct AnimalOutput {
    /// Skinned skin and eyes: `uv0`, normals, weights.
    pub mesh: Mesh,
    /// The same with a quarter of the triangles.
    pub far: Mesh,
    /// Joints named by role; `Bone::role` is set too.
    pub skeleton: Skeleton,
    /// Base colour, PNG.
    pub texture_png: Vec<u8>,
    /// Clips `idle` and `walk` (skeleton index 0).
    pub actions: Vec<Action>,
    /// Ground speed the walk is made for, metres per second.
    pub walk_speed: f32,
    /// Height at the withers, metres.
    pub height: f32,
    /// Notes, e.g. clamped numbers.
    pub warnings: Vec<String>,
}

fn bad(what: &str, e: impl std::fmt::Display) -> ShapeError {
    crate::ops::asset::err("animal", format!("{what}: {e}"), "a buildable animal", "move the dials towards 0.5")
}

/// Grid cell, body units.
const CELL: f32 = 0.0085;
/// Step for the shading normals.
const NORMAL_STEP: f32 = 0.0045;

/// The face magnified, to spend triangles and texels there.
struct Lens {
    c: Vec3,
    gain: f32,
    r: [f32; 2],
}

impl Lens {
    fn new(l: &Layout, gain: f32) -> Lens {
        let s = l.head.s;
        Lens { c: l.head.to_body([0.0, 0.03, 0.17]), gain, r: [0.24 * s, 0.70 * s] }
    }
    fn apply(&self, p: Vec3) -> Vec3 {
        let d = sub(p, self.c);
        let r = dot(d, d).sqrt();
        let t = ((r - self.r[0]) / (self.r[1] - self.r[0])).clamp(0.0, 1.0);
        let f = 1.0 - t * t * (3.0 - 2.0 * t);
        add(self.c, scale(d, 1.0 + (self.gain - 1.0) * f))
    }
}

/// Eyeball: a sphere with its pole along the gaze.
fn eyeball(c: Vec3, r: f32, g: Vec3, around: usize, along: usize) -> (Vec<Vec3>, Vec<Vec3>, Vec<[u32; 3]>) {
    let gx = normalize(crate::math::cross([0.0, 1.0, 0.0], g));
    let gy = crate::math::cross(g, gx);
    let mut nrm = vec![g];
    for i in 1..along {
        let a = std::f32::consts::PI * i as f32 / along as f32;
        let (sa, ca) = (libm::sinf(a), libm::cosf(a));
        for k in 0..around {
            let b = std::f32::consts::TAU * k as f32 / around as f32;
            let (x, y) = (sa * libm::cosf(b), sa * libm::sinf(b));
            nrm.push(add(scale(g, ca), add(scale(gx, x), scale(gy, y))));
        }
    }
    nrm.push(scale(g, -1.0));
    let last = nrm.len() as u32 - 1;
    let ring = |i: usize, k: usize| (1 + (i - 1) * around + k % around) as u32;
    let mut t = Vec::new();
    for k in 0..around {
        t.push([0, ring(1, k), ring(1, k + 1)]);
        for i in 1..along - 1 {
            t.push([ring(i, k), ring(i + 1, k), ring(i + 1, k + 1)]);
            t.push([ring(i, k), ring(i + 1, k + 1), ring(i, k + 1)]);
        }
        t.push([last, ring(along - 1, k + 1), ring(along - 1, k)]);
    }
    (nrm.iter().map(|n| add(c, scale(*n, r))).collect(), nrm, t)
}

/// Builds the animal `spec` describes.
///
/// ```
/// use meshforge::ops::creature::{animal, AnimalSpec, Species};
/// let mut spec = AnimalSpec::new(Species::Dog);
/// spec.leg_length = 0.3;
/// let dog = animal(&spec).unwrap();
/// assert!(dog.mesh.num_faces() <= 8000);
/// assert!(dog.skeleton.find("ankle.L").is_some());
/// ```
pub fn animal(spec: &AnimalSpec) -> Result<AnimalOutput, ShapeError> {
    let (spec, warnings) = spec.validated()?;
    let l = layout::layout(&spec);
    let coat = coat::coat(&spec);

    // Skin, simplified with the face magnified, back on the exact surface.
    let soup = field::extract(&l.field, CELL);
    let (pos, tris) = largest_piece(soup.pos, soup.tris);
    let lens = Lens::new(&l, 1.75);
    let warped: Vec<Vec3> = pos.iter().map(|&p| lens.apply(p)).collect();
    let flat: Vec<u32> = tris.iter().flatten().copied().collect();
    let mut m = Mesh::from_triangles(&warped, &flat).map_err(|e| bad("skin", e))?;
    let mut rest = pos;
    rest.resize(m.vertex_slots(), [0.0; 3]);
    m.set_attr(AttrDomain::Vertex, "rest", AttrData::Vec3(rest)).map_err(|_| bad("skin", "vertex count"))?;
    let (around, along) = (14, 8);
    let eye_tris = 2 * 2 * around * (along - 1);
    let opts = DecimateOptions { hausdorff_guard: false, ..Default::default() };
    decimate(&mut m, DecimateTarget::Triangles(NEAR_TRIANGLES - eye_tris), &opts).map_err(|e| bad("simplify", e))?;
    let mut rest = match m.attr(AttrDomain::Vertex, "rest") {
        Some(AttrData::Vec3(v)) => v.clone(),
        _ => return Err(bad("simplify", "lost the positions")),
    };
    rest = map_n(rest.len(), |i| l.field.project(rest[i], 2, NORMAL_STEP));
    let skin_n = rest.len();
    let mut tris = m.to_triangles();
    let skin_tris = tris.len();
    let mut nrm: Vec<Vec3> = map_n(skin_n, |i| l.field.normal(rest[i], NORMAL_STEP));
    let mut ao: Vec<f32> = map_n(skin_n, |i| coat::openness(&l, rest[i], nrm[i]));
    let mut pos = rest;

    // Eyes.
    let (ec, er, eg) = l.eye;
    let mut eye_range = Vec::new();
    for sx in [1.0f32, -1.0] {
        let f = |v: Vec3| [v[0] * sx, v[1], v[2]];
        let base = pos.len() as u32;
        let (p, n, t) = eyeball(f(ec), er, f(eg), around, along);
        ao.extend(vec![1.0; p.len()]);
        pos.extend(p);
        nrm.extend(n);
        tris.extend(t.iter().map(|t| t.map(|i| i + base)));
        eye_range.push(base as usize..pos.len());
    }

    // UVs on the magnified shape.
    let flat: Vec<u32> = tris.iter().flatten().copied().collect();
    let lens = Lens::new(&l, 1.6);
    let big: Vec<Vec3> = pos.iter().map(|&p| lens.apply(p)).collect();
    let mut mesh = Mesh::from_triangles(&big, &flat).map_err(|e| bad("mesh", e))?;
    if mesh.vertex_slots() != pos.len() {
        return Err(bad("mesh", "the skin touches itself"));
    }
    let uv_opts = UnwrapOptions { max_deviation_deg: 24.0, margin: 6.0 / TEXTURE_PX as f32, ..Default::default() };
    unwrap(&mut mesh, &uv_opts).map_err(|e| bad("unwrap", e))?;
    let u = l.unit;
    for (d, p) in mesh.positions_mut().iter_mut().zip(&pos) {
        *d = scale(*p, u);
    }

    // Texture.
    let faces: Vec<_> = mesh.faces().collect();
    let uv = mesh.attr(AttrDomain::Corner, UV0).and_then(|a| a.as_vec2()).ok_or_else(|| bad("unwrap", "no uvs"))?;
    let corners: Vec<[coat::BakeCorner; 3]> = faces
        .iter()
        .map(|&f| {
            let mut out = [coat::BakeCorner::default(); 3];
            for (o, h) in out.iter_mut().zip(mesh.face_halfedges(f)) {
                let v = mesh.from_vertex(h).index();
                *o = coat::BakeCorner { uv: uv[h.index()], p: pos[v], n: nrm[v], ao: ao[v] };
            }
            out
        })
        .collect();
    let px = coat::bake(&l, &coat, &corners, skin_tris, TEXTURE_PX as usize);
    let texture_png = encode(TEXTURE_PX, TEXTURE_PX, PngColor::Rgb, &px).map_err(|e| bad("texture", e))?;

    // Skeleton and weights.
    let mut skeleton = Skeleton::new();
    for j in &l.joints {
        let p = scale(j.pos, u);
        let mut bind = crate::math::MAT4_IDENTITY;
        bind[12..15].copy_from_slice(&p);
        skeleton.bones.push(Bone {
            name: j.role.clone(),
            parent: j.parent.map(|p| p as u16),
            bind,
            role: Some(j.role.clone()),
        });
    }
    let weights = weigh(&l, &skeleton, mesh.positions(), &flat[..skin_tris * 3], skin_n, &eye_range)?;
    mesh.set_skin_weights(weights).map_err(|_| bad("weights", "vertex count"))?;

    // Far version, then normals on both.
    let mut far = mesh.clone();
    let far_opts = DecimateOptions { hausdorff_guard: false, preserve_seams: false, max_influences: 4, ..Default::default() };
    decimate(&mut far, DecimateTarget::Triangles(FAR_TRIANGLES), &far_opts).map_err(|e| bad("far version", e))?;
    set_custom_normals(&mut mesh, None, |_| [0.0; 3]);
    let vn: Vec<Vec3> = nrm;
    let from: Vec<usize> = (0..mesh.halfedge_slots()).map(|h| mesh.from_vertex(crate::HalfEdgeId(h as u32)).index()).collect();
    set_custom_normals(&mut mesh, None, |h| vn[from[h.index()]]);
    shade_far(&l, &mut far);

    let g = gait::clips(&l);
    Ok(AnimalOutput {
        mesh,
        far,
        skeleton,
        texture_png,
        actions: g.actions,
        walk_speed: g.walk_speed,
        height: l.unit * l.withers,
        warnings,
    })
}

/// Shading normals of the far version from the body itself (eyes: from
/// their centres).
fn shade_far(l: &Layout, far: &mut Mesh) {
    let u = l.unit;
    let (ec, er, _) = l.eye;
    let p: Vec<Vec3> = far.positions().iter().map(|&p| scale(p, 1.0 / u)).collect();
    let n: Vec<Vec3> = map_n(p.len(), |i| {
        let c = [if p[i][0] < 0.0 { -ec[0] } else { ec[0] }, ec[1], ec[2]];
        let d = sub(p[i], c);
        if (dot(d, d).sqrt() - er).abs() < 0.04 * er {
            normalize(d)
        } else {
            l.field.normal(p[i], 2.0 * NORMAL_STEP)
        }
    });
    let from: Vec<usize> = (0..far.halfedge_slots()).map(|h| far.from_vertex(crate::HalfEdgeId(h as u32)).index()).collect();
    set_custom_normals(far, None, |h| n[from[h.index()]]);
}

/// Keeps the piece with the most triangles.
fn largest_piece(pos: Vec<Vec3>, tris: Vec<[u32; 3]>) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let mut up: Vec<u32> = (0..pos.len() as u32).collect();
    fn root(up: &mut [u32], mut i: u32) -> u32 {
        while up[i as usize] != i {
            up[i as usize] = up[up[i as usize] as usize];
            i = up[i as usize];
        }
        i
    }
    for t in &tris {
        for k in 1..3 {
            let (a, b) = (root(&mut up, t[0]), root(&mut up, t[k]));
            up[a.max(b) as usize] = a.min(b);
        }
    }
    let mut n = vec![0usize; pos.len()];
    for t in &tris {
        n[root(&mut up, t[0]) as usize] += 1;
    }
    let best = (0..n.len()).max_by_key(|&i| (n[i], usize::MAX - i)).unwrap_or(0) as u32;
    let mut map = vec![u32::MAX; pos.len()];
    let mut out = Vec::new();
    for i in 0..pos.len() {
        if root(&mut up, i as u32) == best && n[best as usize] > 0 {
            map[i] = out.len() as u32;
            out.push(pos[i]);
        }
    }
    let tris = tris
        .iter()
        .filter(|t| map[t[0] as usize] != u32::MAX)
        .map(|t| t.map(|i| map[i as usize]))
        .collect();
    (out, tris)
}

fn weigh(
    l: &Layout,
    skel: &Skeleton,
    pos: &[Vec3],
    tris: &[u32],
    skin_n: usize,
    eyes: &[std::ops::Range<usize>],
) -> Result<SkinWeights, ShapeError> {
    let roles: Vec<JointRole> = l
        .joints
        .iter()
        .map(|j| {
            if j.role == "root" || j.role.starts_with("eye.") {
                JointRole::NonDeform
            } else {
                JointRole::Deform
            }
        })
        .collect();
    let opts = AutoWeightsOptions { joint_roles: Some(roles), ..Default::default() };
    let out = auto_weights_with(&TriMeshRef::new(&pos[..skin_n], tris), skel, &opts).map_err(|e| bad("weights", e))?;
    let mut w = SkinWeights::new(pos.len());
    for (v, i) in out.weights.iter().enumerate() {
        let inf: Vec<Influence> = (0..4)
            .filter(|&k| i.1[k] > 0.0)
            .map(|k| Influence { bone: i.0[k], weight: i.1[k] })
            .collect();
        w.set(v, &inf).map_err(|e| bad("weights", e))?;
    }
    for (r, side) in eyes.iter().zip(["eye.L", "eye.R"]) {
        let bone = l.joints.iter().position(|j| j.role == side).expect("eye joint") as u16;
        for v in r.clone() {
            w.set(v, &[Influence { bone, weight: 1.0 }]).map_err(|e| bad("weights", e))?;
        }
    }
    Ok(w)
}
