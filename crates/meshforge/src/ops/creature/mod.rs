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
//! The same build, spec and seed give the same bytes. A later release may
//! draw the same spec differently, but [`AnimalSpec::version`] 1 always gives
//! the animals of meshforge 0.7.0, to the bit.
//!
//! Joint roles follow the shared "joint roles for four-legged animals" 1.0:
//! a dog's front "knee" is its `wrist`, its hock is its `ankle`.

mod coat;
mod coat2;
mod face;
mod field;
mod gait;
mod layout;
mod spec;
mod tables;
#[cfg(test)]
mod tests;
mod v1;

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
pub const NEAR_TRIANGLES: usize = 9600;
/// Triangles of the far version, at most.
pub const FAR_TRIANGLES: usize = 2400;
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
    /// Left eye centre and radius: a round socket gets some more.
    eye: Option<(Vec3, f32)>,
}

impl Lens {
    fn new(l: &Layout, gain: f32) -> Lens {
        // A big head already gets its share; magnified too, it would leave
        // the legs a handful of triangles.
        let s = l.head.s;
        let gain = (gain * 1.2 / s).clamp(1.0, gain);
        Lens { c: l.head.to_body([0.0, 0.03, 0.17]), gain, r: [0.24 * s, 0.24 * s + 0.50], eye: l.face.is_none().then_some((l.eye.0, l.eye.1)) }
    }
    fn apply(&self, p: Vec3) -> Vec3 {
        let d = sub(p, self.c);
        let r = dot(d, d).sqrt();
        let t = ((r - self.r[0]) / (self.r[1] - self.r[0])).clamp(0.0, 1.0);
        let f = 1.0 - t * t * (3.0 - 2.0 * t);
        let mut out = add(self.c, scale(d, 1.0 + (self.gain - 1.0) * f));
        for (sx, (c, rad)) in self.eye.iter().flat_map(|&e| [(1.0f32, e), (-1.0, e)]) {
            let d = sub(p, [c[0] * sx, c[1], c[2]]);
            let r = dot(d, d).sqrt() / rad;
            let t = ((r - 1.3) / 2.2).clamp(0.0, 1.0);
            out = add(out, scale(d, 0.45 * (1.0 - t * t * (3.0 - 2.0 * t))));
        }
        out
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
/// assert!(dog.mesh.num_faces() <= 9600);
/// assert!(dog.skeleton.find("ankle.L").is_some());
/// ```
pub fn animal(spec: &AnimalSpec) -> Result<AnimalOutput, ShapeError> {
    if spec.species == Species::Horse {
        return Err(spec::refuse("species", spec.species.name()));
    }
    build(spec, TEXTURE_PX)
}

/// What [`build`] adds to its measurements (triangles, far triangles, feet)
/// before it judges them: nothing, but tests use it to see each warning
/// arrive.
#[cfg(not(test))]
fn missed() -> (usize, usize, f32) {
    (0, 0, 0.0)
}
#[cfg(test)]
use tests::missed;

fn build(spec: &AnimalSpec, px: u32) -> Result<AnimalOutput, ShapeError> {
    let miss = missed();
    let (spec, mut warnings) = spec.validated()?;
    let l = layout::layout(&spec);
    let coat = coat::coat(&spec);

    // Skin, simplified with the face magnified, back on the exact surface.
    let soup = field::extract(&l.field, CELL);
    let (mut pos, tris) = largest_piece(soup.pos, soup.tris);
    if !l.old {
        relax_ears(&l, &mut pos, &tris);
    }
    let lens = Lens::new(&l, 1.75);
    let warped: Vec<Vec3> = pos.iter().map(|&p| lens.apply(p)).collect();
    let flat: Vec<u32> = tris.iter().flatten().copied().collect();
    let mut m = Mesh::from_triangles(&warped, &flat).map_err(|e| bad("skin", e))?;
    let mut rest = pos;
    rest.resize(m.vertex_slots(), [0.0; 3]);
    m.set_attr(AttrDomain::Vertex, "rest", AttrData::Vec3(rest)).map_err(|_| bad("skin", "vertex count"))?;
    let (around, along) = (14, 8);
    let eye_tris = 2 * 2 * around * (along - 1);
    let lid_tris = if l.face.is_some() { face::LID_TRIANGLES } else { 0 };
    let opts = DecimateOptions { hausdorff_guard: false, ..Default::default() };
    decimate(&mut m, DecimateTarget::Triangles(NEAR_TRIANGLES - eye_tris - lid_tris), &opts).map_err(|e| bad("simplify", e))?;
    let rest = match m.attr(AttrDomain::Vertex, "rest") {
        Some(AttrData::Vec3(v)) => v.clone(),
        _ => return Err(bad("simplify", "lost the positions")),
    };
    let raw = rest;
    let mut rest = map_n(raw.len(), |i| l.field.project(raw[i], 2, NORMAL_STEP));
    if !l.old {
        // The edge of an ear is thinner than a triangle: all its corners on
        // one line, or it looks like a saw.
        let ear = &l.field.prims[l.parts.ear];
        rest = map_n(rest.len(), |i| Some(rest[i]).filter(|&p| ear.eval(p) < 0.004 && clear_of_head(&l, p)).and_then(|p| ear.to_edge(p)).unwrap_or(rest[i]));
    }
    let skin_n = rest.len();
    let mut tris = m.to_triangles();
    let skin_tris = tris.len();
    warnings.extend(too_many("the animal", skin_tris + eye_tris + lid_tris + miss.0, NEAR_TRIANGLES));
    let mut nrm: Vec<Vec3> = map_n(skin_n, |i| l.field.normal(rest[i], NORMAL_STEP));
    settle(&mut rest, &mut nrm, &tris, Some(&raw), |_, p| l.field.normal(p, NORMAL_STEP));
    untangle(&mut rest, &mut nrm, &tris, &raw, &l.field);
    let mut ao: Vec<f32> = map_n(skin_n, |i| coat::openness(&l.field, rest[i], nrm[i]));
    let mut pos = rest;
    if !l.old {
        blend_into_lids(&l, &pos, &mut nrm, &mut ao);
    }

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
    let eyes = skin_tris..tris.len();

    // Lids.
    let mut rim = vec![0.0f32; pos.len()];
    let lid_from = pos.len();
    if let Some(f) = &l.face {
        let s = face::lids(&l, f);
        for sx in [1.0f32, -1.0] {
            let m = |v: &Vec3| [v[0] * sx, v[1], v[2]];
            let base = pos.len() as u32;
            pos.extend(s.pos.iter().map(m));
            nrm.extend(s.nrm.iter().map(m));
            ao.extend(&s.ao);
            rim.extend(&s.rim);
            tris.extend(s.tris.iter().map(|&[a, b, c]| if sx > 0.0 { [a, b, c] } else { [a, c, b] }.map(|i| i + base)));
        }
    }

    // UVs on the magnified shape.
    let flat: Vec<u32> = tris.iter().flatten().copied().collect();
    let lens = Lens::new(&l, 1.6);
    let mut big: Vec<Vec3> = pos.iter().map(|&p| lens.apply(p)).collect();
    for r in &eye_range {
        let c = pos[r.start..r.end].iter().fold([0.0; 3], |a, p| add(a, *p));
        let c = scale(c, 1.0 / r.len() as f32);
        for i in r.clone() {
            big[i] = add(c, scale(sub(pos[i], c), 3.2));
        }
    }
    for i in lid_from..pos.len() {
        let c = [if pos[i][0] < 0.0 { -ec[0] } else { ec[0] }, ec[1], ec[2]];
        big[i] = add(c, scale(sub(pos[i], c), 2.4));
    }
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
                *o = coat::BakeCorner { uv: uv[h.index()], p: pos[v], n: nrm[v], ao: ao[v], rim: rim[v] };
            }
            out
        })
        .collect();
    let image = coat::bake(&l, &coat, &corners, eyes, px as usize);
    let texture_png = encode(px, px, PngColor::Rgb, &image).map_err(|e| bad("texture", e))?;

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
    // Eyes and lids are not in the field: they bring their normals along.
    let own = (0..mesh.vertex_slots()).map(|i| if i < skin_n { [0.0; 3] } else { nrm[i] }).collect();
    far.set_attr(AttrDomain::Vertex, "own", AttrData::Vec3(own)).map_err(|_| bad("far version", "vertex count"))?;
    let far_opts = DecimateOptions { hausdorff_guard: false, preserve_seams: false, max_influences: 4, ..Default::default() };
    decimate(&mut far, DecimateTarget::Triangles(FAR_TRIANGLES), &far_opts).map_err(|e| bad("far version", e))?;
    warnings.extend(too_many("its far version", far.num_faces() + miss.1, FAR_TRIANGLES));
    corner_normals(&mut mesh, &nrm);
    shade_far(&l, &mut far);

    let g = gait::clips(&l);
    warnings.extend(feet_miss(g.short + miss.2, l.unit));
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

/// Whether an ear at `p` is well away from all else.
fn clear_of_head(l: &Layout, p: Vec3) -> bool {
    l.field.prims.iter().enumerate().all(|(i, s)| i == l.parts.ear || s.op == field::Op::Cut || s.eval(p) > 0.030)
}

/// Evens out the grid's steps along the thin edges of the ears.
fn relax_ears(l: &Layout, pos: &mut [Vec3], tris: &[[u32; 3]]) {
    let ear = &l.field.prims[l.parts.ear];
    let on = map_n(pos.len(), |i| ear.eval(pos[i]) < 0.004 && clear_of_head(l, pos[i]));
    let mut slot = vec![u32::MAX; pos.len()];
    let ids: Vec<usize> = (0..pos.len()).filter(|&i| on[i]).collect();
    ids.iter().enumerate().for_each(|(k, &i)| slot[i] = k as u32);
    let mut at = vec![([0.0f32; 3], 0.0f32); ids.len()];
    for _ in 0..8 {
        at.fill(([0.0; 3], 0.0));
        for t in tris {
            for k in 0..3 {
                // Inner edges come up once from either side.
                let s = slot[t[k] as usize] as usize;
                if let Some((sum, n)) = at.get_mut(s) {
                    *sum = add(*sum, pos[t[(k + 1) % 3] as usize]);
                    *n += 1.0;
                }
            }
        }
        for (&i, (sum, n)) in ids.iter().zip(&at) {
            pos[i] = scale(add(pos[i], scale(*sum, 1.0 / n.max(1.0))), 0.5);
        }
    }
    // Smoothing thins them: back out onto the surface.
    let back = map_n(ids.len(), |k| l.field.project(pos[ids[k]], 3, NORMAL_STEP));
    ids.iter().zip(back).for_each(|(&i, p)| pos[i] = p);
}

/// The skin around an eye is shaded as if the socket under the lids were not
/// there, just as the lids are: else their outer edge shows as a ring.
fn blend_into_lids(l: &Layout, pos: &[Vec3], nrm: &mut [Vec3], ao: &mut [f32]) {
    let Some(f) = &l.face else { return };
    let whole = face::whole(l);
    let (c, r, _) = f.eye;
    let new = map_n(pos.len(), |i| {
        let p = pos[i];
        let d = sub([p[0].abs(), p[1], p[2]], c);
        // In the socket it stays as it is: nobody sees it.
        let near = dot(d, d) < (2.6 * r) * (2.6 * r) && whole.eval(p).abs() < 0.0025;
        near.then(|| {
            let n = whole.normal(p, NORMAL_STEP);
            (n, coat::openness(&whole, p, n))
        })
    });
    for (i, v) in new.into_iter().enumerate() {
        if let Some((n, a)) = v {
            (nrm[i], ao[i]) = (n, a);
        }
    }
}

/// The warning when simplifying stopped above `most` triangles.
fn too_many(what: &str, got: usize, most: usize) -> Option<String> {
    (got > most).then(|| format!("{what} has {got} triangles, more than the {most} it should have: it could not be simplified further; move the dials towards 0.5"))
}

/// The warning when the legs cannot reach where the walk puts the feet:
/// `short` body units of `unit` metres.
fn feet_miss(short: f32, unit: f32) -> Option<String> {
    let there = short < gait::REACHED; // false for NaN too
    (!there).then(|| {
        format!("the walk's feet miss their place by up to {:.3} m and will slide or float: move leg_length and height towards their defaults", short * unit)
    })
}

/// In a tight crease a triangle can end up turned against the shading of
/// its own corners. Puts the corners of such triangles back to `raw` (where
/// they were before they were moved onto the exact surface), then pulls
/// them towards their neighbours, and at last shades them from the triangles around them. What is left
/// (both sides of a thin blade share all their corners, so no one normal
/// fits) is shaded flat by [`corner_normals`].
fn settle(
    pos: &mut [Vec3],
    nrm: &mut [Vec3],
    tris: &[[u32; 3]],
    raw: Option<&[Vec3]>,
    normal: impl Fn(usize, Vec3) -> Vec3,
) {
    let face = |pos: &[Vec3], t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| pos[i as usize]);
        crate::math::cross(sub(b, a), sub(c, a))
    };
    // Rounds that move corners only, against the surface's own normals.
    const MOVE: usize = 12;
    for round in 0..MOVE + 6 {
        let mut hit = vec![false; pos.len()];
        for t in tris {
            let n = t.iter().fold([0.0; 3], |s, &i| add(s, nrm[i as usize]));
            let c = face(pos, t);
            // Also slivers that point nowhere in particular.
            if dot(n, c) <= 0.05 * dot(c, c).sqrt() {
                t.iter().for_each(|&i| hit[i as usize] = true);
            }
        }
        if !hit.contains(&true) {
            return;
        }
        if round >= 4 {
            // Stubborn: loosen the skin around it too.
            let was = hit.clone();
            for t in tris {
                if t.iter().any(|&i| was[i as usize]) {
                    t.iter().for_each(|&i| hit[i as usize] = true);
                }
            }
        }
        let mut sum = vec![([0.0f32; 3], 0.0f32); pos.len()];
        for t in tris {
            for k in 0..3 {
                let (i, j) = (t[k] as usize, t[(k + 1) % 3] as usize);
                if hit[i] {
                    sum[i] = (add(sum[i].0, pos[j]), sum[i].1 + 1.0);
                }
            }
        }
        if let (0 | 1, Some(raw)) = (round, raw) {
            for i in 0..pos.len() {
                if hit[i] {
                    pos[i] = raw[i];
                }
            }
        } else {
            for i in 0..pos.len() {
                if hit[i] && sum[i].1 > 0.0 {
                    pos[i] = add(scale(pos[i], 0.6), scale(sum[i].0, 0.4 / sum[i].1));
                }
            }
        }
        if round < MOVE {
            for i in 0..pos.len() {
                if hit[i] {
                    nrm[i] = normal(i, pos[i]);
                }
            }
            continue;
        }
        let mut around = vec![[0.0f32; 3]; pos.len()];
        for t in tris {
            if t.iter().any(|&i| hit[i as usize]) {
                let c = face(pos, t);
                t.iter().for_each(|&i| around[i as usize] = add(around[i as usize], c));
            }
        }
        for i in 0..pos.len() {
            if hit[i] && dot(around[i], around[i]) > 0.0 {
                nrm[i] = normalize(around[i]);
            }
        }
    }
}

/// Last resort for the few triangles [`settle`] leaves turned over: moves
/// one corner at a time to the best of a few places nearby, best meaning
/// fewest triangles around it that face into the body.
fn untangle(pos: &mut [Vec3], nrm: &mut [Vec3], tris: &[[u32; 3]], raw: &[Vec3], field: &field::Field) {
    let turned = |pos: &[Vec3], t: &[u32; 3]| {
        let p = t.map(|i| pos[i as usize]);
        let c = crate::math::cross(sub(p[1], p[0]), sub(p[2], p[0]));
        if dot(c, c) < 1e-14 {
            return true;
        }
        let mid = field.project(scale(add(add(p[0], p[1]), p[2]), 1.0 / 3.0), 4, NORMAL_STEP);
        let n = [p[0], p[1], p[2], mid].iter().fold([0.0; 3], |s, &q| add(s, field.normal(q, NORMAL_STEP)));
        dot(c, n) <= 0.05 * dot(c, c).sqrt()
    };
    for _ in 0..4 {
        let bad: Vec<usize> = {
            let p = &*pos;
            map_n(tris.len(), |i| turned(p, &tris[i])).iter().enumerate().filter(|(_, &b)| b).map(|(i, _)| i).collect()
        };
        if bad.is_empty() {
            return;
        }
        for i in bad {
            for v in tris[i] {
                if !turned(pos, &tris[i]) {
                    break;
                }
                let around: Vec<[u32; 3]> = tris.iter().filter(|t| t.contains(&v)).copied().collect();
                let v = v as usize;
                let was = pos[v];
                let mut mean = [0.0; 3];
                let mut places = vec![raw[v]];
                for t in &around {
                    for &o in t.iter().filter(|&&o| o as usize != v) {
                        mean = add(mean, scale(pos[o as usize], 0.5 / around.len() as f32));
                        places.push(scale(add(was, pos[o as usize]), 0.5));
                    }
                }
                places.extend([mean, field.project(mean, 2, NORMAL_STEP), scale(add(mean, was), 0.5)]);
                let mut best = (around.iter().filter(|t| turned(pos, t)).count(), was);
                for q in places {
                    pos[v] = q;
                    let n = around.iter().filter(|t| turned(pos, t)).count();
                    if n < best.0 {
                        best = (n, q);
                    }
                }
                pos[v] = best.1;
                if best.1 != was {
                    nrm[v] = field.normal(best.1, NORMAL_STEP);
                }
            }
        }
    }
}

/// Shading normals of the far version from the body itself; eyes and lids
/// have theirs with them.
fn shade_far(l: &Layout, far: &mut Mesh) {
    let u = l.unit;
    let own = match far.remove_attr(AttrDomain::Vertex, "own") {
        Some(AttrData::Vec3(v)) => v,
        _ => vec![[0.0; 3]; far.vertex_slots()],
    };
    let p: Vec<Vec3> = far.positions().iter().map(|&p| scale(p, 1.0 / u)).collect();
    let normal = |i: usize, p: Vec3| {
        if dot(own[i], own[i]) > 1e-6 {
            normalize(own[i])
        } else {
            l.field.normal(p, 2.0 * NORMAL_STEP)
        }
    };
    let mut n: Vec<Vec3> = map_n(p.len(), |i| normal(i, p[i]));
    let mut p = p;
    settle(&mut p, &mut n, &far.to_triangles(), None, normal);
    for (d, p) in far.positions_mut().iter_mut().zip(&p) {
        *d = scale(*p, u);
    }
    // Simplifying can push a corner just past the texture's edge.
    if let Some(uv) = far.attr_mut(AttrDomain::Corner, UV0).and_then(|a| match a {
        AttrData::Vec2(v) => Some(v),
        _ => None,
    }) {
        uv.iter_mut().flatten().for_each(|x| *x = x.clamp(0.0, 1.0));
    }
    corner_normals(far, &n);
}

/// Shades every corner with its vertex's normal, except on triangles that
/// face against those: they get their own.
fn corner_normals(m: &mut Mesh, n: &[Vec3]) {
    let mut out = vec![[0.0f32, 1.0, 0.0]; m.halfedge_slots()];
    for f in m.faces() {
        let h: Vec<_> = m.face_halfedges(f).collect();
        let v: Vec<usize> = h.iter().map(|&h| m.from_vertex(h).index()).collect();
        let p = |i: usize| m.position(m.from_vertex(h[i]));
        let c = crate::math::cross(sub(p(1), p(0)), sub(p(2), p(0)));
        let against = v.iter().any(|&i| dot(n[i], c) < 0.0) && dot(v.iter().fold([0.0; 3], |s, &i| add(s, n[i])), c) <= 0.0;
        let own = against && dot(c, c) > 0.0;
        for (h, &i) in h.iter().zip(&v) {
            out[h.index()] = if own { normalize(c) } else { n[i] };
        }
    }
    set_custom_normals(m, None, |h| out[h.index()]);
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
    for (v, inf) in trunk_weights(l, pos, tris, &out.weights).iter().enumerate() {
        w.set(v, inf).map_err(|e| bad("weights", e))?;
    }
    // Lids move with the skin they lie on.
    let lids: Vec<usize> = (eyes.iter().map(|r| r.end).max().unwrap_or(skin_n)..pos.len()).collect();
    let near = map_n(lids.len(), |i| {
        let far = |j: &usize| {
            let d = sub(pos[*j], pos[lids[i]]);
            dot(d, d)
        };
        (0..skin_n).min_by(|a, b| far(a).total_cmp(&far(b)).then(a.cmp(b))).unwrap_or(0)
    });
    for (v, j) in lids.iter().zip(near) {
        let inf = w.get(j).to_vec();
        w.set(*v, &inf).map_err(|e| bad("weights", e))?;
    }
    for (r, side) in eyes.iter().zip(["eye.L", "eye.R"]) {
        let bone = l.joints.iter().position(|j| j.role == side).expect("eye joint") as u16;
        for v in r.clone() {
            w.set(v, &[Influence { bone, weight: 1.0 }]).map_err(|e| bad("weights", e))?;
        }
    }
    Ok(w)
}

/// A short edge between two very different weight rows tears long when the
/// joints move apart. Pulls such rows together until no edge changes more
/// than its length allows.
fn limit_slope(w: &mut [Vec<f32>], tris: &[u32], len: &[[f32; 3]], most: usize) {
    for _ in 0..most {
        // Every inner edge comes up twice, once per triangle: harmless.
        let steep = map_n(len.len(), |i| {
            [0, 1, 2].map(|k| {
                let (a, b) = (tris[3 * i + k] as usize, tris[3 * i + (k + 1) % 3] as usize);
                let d = 0.5 * w[a].iter().zip(&w[b]).map(|(x, y)| (x - y).abs()).sum::<f32>();
                let most = 0.06 + 3.0 * len[i][k];
                if d > most { 1.0 - most / d } else { 0.0 }
            })
        });
        let mut pull: Vec<Option<(Vec<f32>, f32)>> = vec![None; w.len()];
        for (i, s) in steep.iter().enumerate() {
            for (k, &e) in s.iter().enumerate().filter(|(_, &e)| e > 0.0) {
                let (a, b) = (tris[3 * i + k] as usize, tris[3 * i + (k + 1) % 3] as usize);
                for (v, o) in [(a, b), (b, a)] {
                    let (sum, n) = pull[v].get_or_insert_with(|| (vec![0.0; w[v].len()], 0.0));
                    for ((s, x), y) in sum.iter_mut().zip(&w[v]).zip(&w[o]) {
                        *s += 0.5 * e * (y - x);
                    }
                    *n += 1.0;
                }
            }
        }
        if pull.iter().all(Option::is_none) {
            return;
        }
        for (row, p) in w.iter_mut().zip(pull) {
            if let Some((sum, n)) = p {
                for (x, s) in row.iter_mut().zip(sum) {
                    *x += s / n;
                }
            }
        }
    }
}

/// Heat gives the belly between two legs to the legs, which then drag it
/// along. Leg joints keep only skin on or next to their own limb; the rest
/// goes to the spine beside it. A few smoothing passes hide the border.
fn trunk_weights(l: &Layout, pos: &[Vec3], tris: &[u32], heat: &[([u16; 4], [f32; 4])]) -> Vec<Vec<Influence>> {
    let step = |a: f32, b: f32, x: f32| {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    // Per joint: 0 trunk, else limb (1 front, 2 hind), lower part, side.
    let kind: Vec<(u8, bool, f32)> = l
        .joints
        .iter()
        .map(|j| {
            let (n, s) = j.role.split_once('.').unwrap_or((&j.role, ""));
            let side = if s == "L" { 1.0 } else { -1.0 };
            match n {
                "scapula" | "shoulder" => (1, false, side),
                "elbow" | "wrist" | "fore_toes" => (1, true, side),
                "hip" => (2, false, side),
                "knee" | "ankle" | "hind_toes" => (2, true, side),
                _ => (0, false, 0.0),
            }
        })
        .collect();
    let hand: Vec<bool> = l.joints.iter().map(|j| ["wrist.", "fore_toes.", "ankle.", "hind_toes."].iter().any(|h| j.role.starts_with(h))).collect();
    let trunk: Vec<usize> = (0..l.joints.len())
        .filter(|&i| l.joints[i].role == "pelvis" || l.joints[i].role.starts_with("spine."))
        .collect();
    let tail: Vec<usize> = (0..l.joints.len()).filter(|&i| l.joints[i].role.starts_with("tail.")).collect();
    let nj = l.joints.len();
    let u = 1.0 / l.unit;
    let cut: Vec<(Vec<f32>, bool)> = map_n(heat.len(), |v| {
        let p = scale(pos[v], u);
        let d = |i: usize| l.field.prims[i].eval(p);
        let (f0, f1) = l.parts.feet;
        let fm = (f0 + f1) / 2;
        let foot = |r: std::ops::Range<usize>| if p[1] < 0.2 { r.map(d).fold(f32::MAX, f32::min) } else { f32::MAX };
        let limb = [d(l.parts.limbs[0]).min(foot(f0..fm)), d(l.parts.limbs[1]).min(foot(fm..f1))];
        let mass = [d(l.parts.masses[0]).min(limb[0]), d(l.parts.masses[1]).min(limb[1])];
        let chest = d(0);
        // Tail hair beside a leg belongs to the tail.
        let on_tail = step(-0.004, 0.012, mass[1] - (l.parts.tail.0..l.parts.tail.1).map(d).fold(f32::MAX, f32::min));
        let mut row = vec![0.0f32; nj];
        let mut lost = 0.0;
        let mut hair = 0.0;
        for k in 0..4 {
            let (j, x) = (heat[v].0[k] as usize, heat[v].1[k]);
            let (limb_no, low, side) = kind[j];
            let keep = if limb_no == 0 {
                1.0
            } else {
                let i = limb_no as usize - 1;
                // Chest skin beside the leg stays with the chest, also where
                // a deep chest hangs below the elbow.
                let near = if low { step(0.040, 0.004, limb[i]) * if hand[j] { step(0.010, 0.060, chest - limb[i]) } else { step(-0.005, 0.030, chest - limb[i]) } } else { step(0.075, 0.005, mass[i]) };
                near * if low { step(-0.02, 0.02, p[0] * side) } else { step(-0.035, 0.035, p[0] * side) }
            };
            let x = if limb_no == 0 {
                x
            } else {
                hair += x * on_tail;
                x * (1.0 - on_tail)
            };
            row[j] += x * keep;
            lost += x * (1.0 - keep);
        }
        if hair > 0.0 {
            // The two nearest tail joints, the nearer one more.
            let far = |i: usize| {
                let d = sub(p, l.joints[i].pos);
                dot(d, d).sqrt()
            };
            let mut by: Vec<(f32, usize)> = tail.iter().map(|&i| (far(i), i)).collect();
            by.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let f = by[1].0 / (by[0].0 + by[1].0).max(1e-6);
            row[by[0].1] += hair * f;
            row[by[1].1] += hair * (1.0 - f);
        }
        if lost > 0.0 {
            // Between the two trunk joints around this point.
            let z = p[2];
            let at = |i: usize| l.joints[trunk[i]].pos[2];
            let n = trunk.len();
            let i = (1..n - 1).find(|&i| z < at(i)).unwrap_or(n - 1);
            let f = ((z - at(i - 1)) / (at(i) - at(i - 1))).clamp(0.0, 1.0);
            row[trunk[i - 1]] += lost * (1.0 - f);
            row[trunk[i]] += lost * f;
        }
        // Where a leg leaves the trunk, or weight was moved.
        (row, lost + hair > 0.002 || (chest < 0.05 && limb[0].min(limb[1]) < 0.08))
    });
    let (mut w, mut border): (Vec<Vec<f32>>, Vec<bool>) = cut.into_iter().unzip();
    let mut near: Vec<Vec<u32>> = vec![Vec::new(); heat.len()];
    for t in tris.chunks_exact(3) {
        for k in 0..3 {
            near[t[k] as usize].push(t[(k + 1) % 3]);
        }
    }
    for _ in 0..3 {
        let was = border.clone();
        for t in tris.chunks_exact(3) {
            if t.iter().any(|&i| was[i as usize]) {
                t.iter().for_each(|&i| border[i as usize] = true);
            }
        }
    }
    // More passes where weights were moved: that border is the sharpest.
    for pass in 0..20 {
        w = map_n(w.len(), |v| {
            if near[v].is_empty() || (pass >= 3 && !border[v]) {
                return w[v].clone();
            }
            let k = 0.5 / near[v].len() as f32;
            let mut row: Vec<f32> = w[v].iter().map(|x| 0.5 * x).collect();
            for &o in &near[v] {
                for (a, b) in row.iter_mut().zip(&w[o as usize]) {
                    *a += k * b;
                }
            }
            row
        });
    }
    let len: Vec<[f32; 3]> = tris
        .chunks_exact(3)
        .map(|t| {
            [0, 1, 2].map(|k| {
                let d = sub(pos[t[k] as usize], pos[t[(k + 1) % 3] as usize]);
                dot(d, d).sqrt() * u
            })
        })
        .collect();
    limit_slope(&mut w, tris, &len, if l.old { 60 } else { 200 });
    w.iter()
        .map(|row| {
            // Four bones at most. Dropping the rest outright makes neighbours
            // that drop different bones jump apart, so everyone gives up as
            // much as the fifth has: that fades to nothing where the fifth
            // and the fourth trade places.
            let mut top = row.clone();
            top.sort_by(|a, b| b.total_cmp(a));
            let fifth = if top[0] > top[4] { top[4] } else { 0.0 };
            let mut inf: Vec<Influence> = row
                .iter()
                .enumerate()
                .filter(|(_, &x)| x > fifth)
                .map(|(j, &x)| Influence { bone: j as u16, weight: x - fifth })
                .collect();
            let n = crate::skin::prune_top_k(&mut inf, 4);
            inf.truncate(n);
            // Specks cost a slot and move nothing.
            let sum: f32 = inf.iter().map(|i| i.weight).sum();
            inf.retain(|i| i.weight >= 0.004 * sum);
            let sum: f32 = inf.iter().map(|i| i.weight).sum();
            inf.iter_mut().for_each(|i| i.weight /= sum);
            inf
        })
        .collect()
}
