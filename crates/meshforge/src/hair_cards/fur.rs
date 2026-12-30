//! Fur on any mesh as shells and fins, the real-time fur technique for
//! short dense hair (animals, plush, moss, velvet).
//!
//! * **Shells**: `layers` copies of the surface pushed out along the
//!   smooth vertex normals to `length * (k + 1) / layers`, drooping by
//!   `gravity * length * f^2` along `-Y` at height fraction `f`. All
//!   layers sample one tiling **fur texture** whose alpha is each hair's
//!   height (0 between hairs); layer `k` is drawn alpha-tested at cutoff
//!   [`FurShells::cutoffs`]`[k] = (k + 0.5) / layers`, so a hair shows up to
//!   its own height and tapers as layers thin out (one material per layer
//!   in glTF, `alphaMode` `MASK`).
//! * **Fins**: one quad per mesh edge, standing along the edge's averaged
//!   normal, `length` tall, textured with a side view of hair (the **fin
//!   texture**), so the silhouette reads as fur where shells are seen
//!   edge-on.
//!
//! UVs: shells reuse the mesh's `uv0` scaled by `uv_scale` (the texture
//! repeats); without `uv0` they use a box projection of the positions.
//! Fins run `u` along the edge (scaled by its length) and `v` from root (0)
//! to tip (1). Output depends only on the inputs and options.

use crate::attr::{AttrDomain, NORMAL, UV0};
use crate::math::{add, cross, length, normalize, scale, sub, Point3, Vec3};
use crate::mesh::Mesh;

/// Options of [`shells`] and [`fins`].
#[derive(Clone, Debug, PartialEq)]
pub struct FurOptions {
    /// Shell layers (1..=64).
    pub layers: u32,
    /// Fur length (scene units).
    pub length: f32,
    /// Droop at the tips as a fraction of the length, along `-Y` (0..=1).
    pub gravity: f32,
    /// UV repeats per unit of `uv0` (or per scene unit with the box
    /// projection).
    pub uv_scale: f32,
    /// Fins: only edges whose faces meet at more than this angle (degrees;
    /// 0: every edge). Fins matter most on the silhouette, and curved
    /// regions have the most silhouette edges.
    pub fin_min_angle_deg: f32,
}

impl Default for FurOptions {
    fn default() -> Self {
        FurOptions {
            layers: 16,
            length: 0.02,
            gravity: 0.3,
            uv_scale: 4.0,
            fin_min_angle_deg: 0.0,
        }
    }
}

/// Why fur could not be made.
#[derive(Clone, Debug, PartialEq)]
pub struct FurError(pub String);

impl std::fmt::Display for FurError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "fur: {}", self.0)
    }
}

impl std::error::Error for FurError {}

/// Shell layers: one vertex/triangle set per layer, innermost first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FurShells {
    /// Layer `k`'s vertex positions.
    pub positions: Vec<Vec<Point3>>,
    /// Smooth normals (shared by every layer).
    pub normals: Vec<Vec3>,
    /// UVs (shared by every layer).
    pub uvs: Vec<[f32; 2]>,
    /// Triangles (shared by every layer).
    pub triangles: Vec<[u32; 3]>,
    /// Alpha cutoff of each layer.
    pub cutoffs: Vec<f32>,
}

impl FurShells {
    /// Layer `k` as a mesh with `uv0` and corner normals.
    pub fn layer_mesh(&self, k: usize) -> Mesh {
        strip_mesh(
            &self.positions[k],
            &self.normals,
            &self.uvs,
            &self.triangles,
        )
    }

    /// Vertices per layer (every layer has the same).
    pub fn vertices_per_layer(&self) -> usize {
        self.normals.len()
    }

    /// Every layer in one mesh with `uv0` and corner normals, innermost
    /// first: layer `k` owns vertices `k * V .. (k + 1) * V` (`V` =
    /// [`FurShells::vertices_per_layer`]) and, in triangle order, faces
    /// `k * T .. (k + 1) * T`. [`FurShells::layer_of_vertex`] maps back.
    /// This holds for what [`shells`] returns. In shells made by hand, a
    /// vertex whose triangles are not one fan gets copies, and those come
    /// after all the layers.
    pub fn mesh(&self) -> Mesh {
        let v = self.vertices_per_layer();
        let n = self.positions.len();
        let pos: Vec<Point3> = self.positions.concat();
        let nrm: Vec<Vec3> = (0..n).flat_map(|_| self.normals.iter().copied()).collect();
        let uvs: Vec<[f32; 2]> = (0..n).flat_map(|_| self.uvs.iter().copied()).collect();
        let tris: Vec<[u32; 3]> = (0..n)
            .flat_map(|k| {
                let o = (k * v) as u32;
                self.triangles.iter().map(move |t| t.map(|i| i + o))
            })
            .collect();
        strip_mesh(&pos, &nrm, &uvs, &tris)
    }

    /// The layer a vertex of [`FurShells::mesh`] belongs to.
    pub fn layer_of_vertex(&self, vertex: usize) -> usize {
        vertex / self.vertices_per_layer().max(1)
    }
}

/// Fin quads (two triangles each), one per chosen edge.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FurFins {
    /// Vertex positions (four per fin: root a, root b, tip a, tip b).
    pub positions: Vec<Point3>,
    /// Normals (across the fin).
    pub normals: Vec<Vec3>,
    /// UVs.
    pub uvs: Vec<[f32; 2]>,
    /// Triangles.
    pub triangles: Vec<[u32; 3]>,
}

impl FurFins {
    /// The fins as one mesh with `uv0` and corner normals.
    pub fn to_mesh(&self) -> Mesh {
        strip_mesh(&self.positions, &self.normals, &self.uvs, &self.triangles)
    }
}

fn strip_mesh(pos: &[Point3], nrm: &[Vec3], uvs: &[[f32; 2]], tris: &[[u32; 3]]) -> Mesh {
    let (mut m, origin) = super::soup_mesh(pos, tris);
    let order: Vec<(usize, usize)> = m
        .faces()
        .flat_map(|f| {
            m.face_halfedges(f)
                .map(|h| (h.index(), origin(m.from_vertex(h).index())))
                .collect::<Vec<_>>()
        })
        .collect();
    if let Some(layer) = m
        .add_attr(AttrDomain::Corner, UV0, crate::attr::AttrKind::Vec2)
        .as_vec2_mut()
    {
        for &(h, v) in &order {
            layer[h] = uvs[v];
        }
    }
    if let Some(layer) = m
        .add_attr(AttrDomain::Corner, NORMAL, crate::attr::AttrKind::Vec3)
        .as_vec3_mut()
    {
        for &(h, v) in &order {
            layer[h] = nrm[v];
        }
    }
    m
}

fn check(o: &FurOptions) -> Result<(), FurError> {
    if !(1..=64).contains(&o.layers) {
        return Err(FurError(format!("layers must be 1..=64, got {}", o.layers)));
    }
    let fin = |v: f32| v.is_finite() && v.abs() <= crate::MAX_COORDINATE;
    if !(fin(o.length) && o.length > 0.0) {
        return Err(FurError(format!("length must be > 0, got {}", o.length)));
    }
    if !(0.0..=1.0).contains(&o.gravity) {
        return Err(FurError(format!(
            "gravity must be 0..=1, got {}",
            o.gravity
        )));
    }
    if !(fin(o.uv_scale) && o.uv_scale > 0.0) {
        return Err(FurError(format!(
            "uv_scale must be > 0, got {}",
            o.uv_scale
        )));
    }
    if !(0.0..=180.0).contains(&o.fin_min_angle_deg) {
        return Err(FurError(format!(
            "fin_min_angle_deg must be 0..=180, got {}",
            o.fin_min_angle_deg
        )));
    }
    Ok(())
}

/// Triangulated surface with one UV per vertex: vertices are split where
/// `uv0` corners differ. That can leave two groups of triangles meeting at
/// one vertex only (corners with equal UVs across a seam): [`split_fans`]
/// parts them where a mesh is made of it.
struct Flat {
    pos: Vec<Point3>,
    nrm: Vec<Vec3>,
    uv: Vec<[f32; 2]>,
    tris: Vec<[u32; 3]>,
    /// Original vertex of each flat vertex.
    src: Vec<u32>,
}

fn flatten(mesh: &Mesh, uv_scale: f32) -> Result<Flat, FurError> {
    let vn = mesh.vertex_normals();
    let uv_layer = mesh.attr(AttrDomain::Corner, UV0).and_then(|a| a.as_vec2());
    let mut out = Flat {
        pos: Vec::new(),
        nrm: Vec::new(),
        uv: Vec::new(),
        tris: Vec::new(),
        src: Vec::new(),
    };
    let mut map: std::collections::HashMap<(u32, [u32; 2]), u32> = std::collections::HashMap::new();
    for t in mesh.triangulate() {
        let mut tri = [0u32; 3];
        for (k, &h) in t.iter().enumerate() {
            let v = mesh.from_vertex(h);
            let p = mesh.position(v);
            if !p
                .iter()
                .all(|c| c.is_finite() && c.abs() <= crate::MAX_COORDINATE)
            {
                return Err(FurError(
                    "the mesh has a non-finite or out-of-range position".into(),
                ));
            }
            let uv = match uv_layer {
                Some(l) => {
                    let u = l[h.index()];
                    [u[0] * uv_scale, u[1] * uv_scale]
                }
                None => box_uv(p, vn[v.index()], uv_scale),
            };
            let key = (v.raw(), [uv[0].to_bits(), uv[1].to_bits()]);
            let id = *map.entry(key).or_insert_with(|| {
                out.pos.push(p);
                let n = normalize(vn[v.index()]);
                out.nrm
                    .push(if length(n) > 0.5 { n } else { [0.0, 1.0, 0.0] });
                out.uv.push(uv);
                out.src.push(v.raw());
                (out.pos.len() - 1) as u32
            });
            tri[k] = id;
        }
        out.tris.push(tri);
    }
    if out.tris.is_empty() {
        return Err(FurError("the mesh has no faces".into()));
    }
    Ok(out)
}

/// Gives every fan of triangles its own vertex, as [`Mesh`] needs it: the
/// mesh builder would add those copies at the end, past every layer's own
/// vertices. Nothing changes where each vertex has one fan.
fn split_fans(fl: &mut Flat) {
    let idx: Vec<u32> = fl.tris.iter().flatten().copied().collect();
    let v = fl.pos.len();
    match Mesh::from_triangles(&fl.pos, &idx) {
        Ok(m) if m.vertex_slots() > v => {}
        _ => return,
    }
    let Ok((m, r)) = Mesh::from_triangles_with_report(&fl.pos, &idx) else {
        return;
    };
    for &o in &r.vertex_origin[v..] {
        let o = o as usize;
        fl.pos.push(fl.pos[o]);
        fl.nrm.push(fl.nrm[o]);
        fl.uv.push(fl.uv[o]);
        fl.src.push(fl.src[o]);
    }
    for (h, &c) in r.corner_origin.iter().enumerate() {
        if c != u32::MAX {
            let from = m.from_vertex(crate::HalfEdgeId::new(h as u32));
            fl.tris[c as usize / 3][c as usize % 3] = from.raw();
        }
    }
}

/// Box projection: the two axes across the normal's largest component.
fn box_uv(p: Point3, n: Vec3, s: f32) -> [f32; 2] {
    let (ax, ay, az) = (n[0].abs(), n[1].abs(), n[2].abs());
    let uv = if ax >= ay && ax >= az {
        [p[2], p[1]]
    } else if ay >= az {
        [p[0], p[2]]
    } else {
        [p[0], p[1]]
    };
    [uv[0] * s, uv[1] * s]
}

fn droop(p: Point3, n: Vec3, h: f32, o: &FurOptions) -> Point3 {
    let f = h / o.length;
    let g = o.gravity * o.length * f * f;
    add(add(p, scale(n, h)), [0.0, -g, 0.0])
}

/// Shell layers over `mesh`.
pub fn shells(mesh: &Mesh, o: &FurOptions) -> Result<FurShells, FurError> {
    check(o)?;
    let mut fl = flatten(mesh, o.uv_scale)?;
    split_fans(&mut fl);
    let n = o.layers as usize;
    let positions = (0..n)
        .map(|k| {
            let h = o.length * (k + 1) as f32 / n as f32;
            fl.pos
                .iter()
                .zip(&fl.nrm)
                .map(|(&p, &nn)| droop(p, nn, h, o))
                .collect()
        })
        .collect();
    Ok(FurShells {
        positions,
        normals: fl.nrm,
        uvs: fl.uv,
        triangles: fl.tris,
        cutoffs: (0..n).map(|k| (k as f32 + 0.5) / n as f32).collect(),
    })
}

/// Fins on the edges of `mesh` (each undirected edge once).
pub fn fins(mesh: &Mesh, o: &FurOptions) -> Result<FurFins, FurError> {
    check(o)?;
    let fl = flatten(mesh, 1.0)?;
    // Edge -> the (one or two) triangle normals beside it, by original
    // vertex ids so UV seams do not split edges.
    let mut edges: std::collections::BTreeMap<(u32, u32), Vec<Vec3>> =
        std::collections::BTreeMap::new();
    for t in &fl.tris {
        let [a, b, c] = t.map(|i| fl.pos[i as usize]);
        let fnrm = normalize(cross(sub(b, a), sub(c, a)));
        for k in 0..3 {
            let (si, sj) = (fl.src[t[k] as usize], fl.src[t[(k + 1) % 3] as usize]);
            edges
                .entry((si.min(sj), si.max(sj)))
                .or_default()
                .push(fnrm);
        }
    }
    let cos_min = o.fin_min_angle_deg.to_radians().cos();
    let mut out = FurFins::default();
    // Flat vertex of each original vertex (first seen).
    let mut first: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
    for (i, &s) in fl.src.iter().enumerate() {
        first.entry(s).or_insert(i);
    }
    for (&(sa, sb), fnrms) in &edges {
        if o.fin_min_angle_deg > 0.0 {
            let sharp = fnrms.len() < 2 || crate::math::dot(fnrms[0], fnrms[1]) < cos_min;
            if !sharp {
                continue;
            }
        }
        let (ia, ib) = (first[&sa], first[&sb]);
        let (pa, pb) = (fl.pos[ia], fl.pos[ib]);
        let (na, nb) = (fl.nrm[ia], fl.nrm[ib]);
        let elen = length(sub(pb, pa));
        if elen <= 0.0 {
            continue;
        }
        let (ta, tb) = (droop(pa, na, o.length, o), droop(pb, nb, o.length, o));
        let across = normalize(cross(sub(pb, pa), add(sub(ta, pa), sub(tb, pb))));
        let across = if length(across) > 0.5 {
            across
        } else {
            [0.0, 0.0, 1.0]
        };
        let first_v = out.positions.len() as u32;
        out.positions.extend_from_slice(&[pa, pb, ta, tb]);
        out.normals.extend_from_slice(&[across; 4]);
        let u1 = elen * o.uv_scale;
        out.uvs
            .extend_from_slice(&[[0.0, 0.0], [u1, 0.0], [0.0, 1.0], [u1, 1.0]]);
        let [r0, r1, t0, t1] = [first_v, first_v + 1, first_v + 2, first_v + 3];
        out.triangles.push([r0, r1, t0]);
        out.triangles.push([r1, t1, t0]);
    }
    Ok(out)
}

/// A tiling fur texture for shells: `size x size` texels of hairs about
/// `hair_px` texels thick, `density` of the texels holding a hair root
/// (0..=1). Alpha is each hair's height (1 for the longest, between
/// `1 - length_random` and 1); colour is `color` (linear) darkened towards
/// the root and varied per hair, stored sRGB.
pub fn shell_texture(
    size: u32,
    density: f32,
    length_random: f32,
    color: [f32; 3],
    seed: u32,
) -> Vec<[u8; 4]> {
    let size = size.clamp(4, 4096) as usize;
    let density = if density.is_finite() {
        density.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let lr = if length_random.is_finite() {
        length_random.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut out = vec![[0u8; 4]; size * size];
    for y in 0..size {
        for x in 0..size {
            let i = (y * size + x) as u32;
            let h = super::bake::hash01(seed, i, 7);
            if h >= density {
                continue;
            }
            let height = 1.0 - lr * super::bake::hash01(seed, i, 8);
            let var = 0.85 + 0.3 * super::bake::hash01(seed, i, 9);
            let c = color.map(|v| (v * var).clamp(0.0, 1.0));
            let a = (height * 255.0 + 0.5) as u8;
            out[y * size + x] = [srgb8(c[0]), srgb8(c[1]), srgb8(c[2]), a.max(1)];
        }
    }
    out
}

/// A fin texture (`width x height`, tiling along `u`): a side view of
/// hairs standing from the root row (`v` = 0, top) towards the tip, each
/// a tapering, slightly leaning line; alpha is coverage.
pub fn fin_texture(
    width: u32,
    height: u32,
    hairs: u32,
    color: [f32; 3],
    seed: u32,
) -> Vec<[u8; 4]> {
    let (w, h) = (
        width.clamp(4, 4096) as usize,
        height.clamp(4, 4096) as usize,
    );
    let mut cov = vec![0.0f32; w * h];
    let mut col = vec![[0.0f32; 3]; w * h];
    for k in 0..hairs.min(1 << 16) {
        let x0 = super::bake::hash01(seed, k, 1) * w as f32;
        let lean = (super::bake::hash01(seed, k, 2) - 0.5) * 0.3 * h as f32;
        let len = (0.6 + 0.4 * super::bake::hash01(seed, k, 3)) * h as f32;
        let var = 0.85 + 0.3 * super::bake::hash01(seed, k, 4);
        let steps = (len.ceil() as usize).max(1);
        for s in 0..steps {
            let t = s as f32 / steps as f32;
            let y = t * len;
            let x = x0 + lean * t * t;
            let r = 0.6 * (1.0 - t) + 0.25;
            let yi = y as usize;
            if yi >= h {
                break;
            }
            for dx in -2i64..=2 {
                let xu = x.floor() as i64 + dx;
                let d = (xu as f32 + 0.5 - x).abs();
                let xi = xu.rem_euclid(w as i64) as usize;
                let c = (r + 0.5 - d).clamp(0.0, 1.0);
                if c > 0.0 {
                    let o = yi * w + xi;
                    cov[o] = 1.0 - (1.0 - cov[o]) * (1.0 - c);
                    let shade = 0.55 + 0.45 * t;
                    for q in 0..3 {
                        col[o][q] = col[o][q].max(color[q] * var * shade);
                    }
                }
            }
        }
    }
    (0..w * h)
        .map(|o| {
            let c = col[o].map(|v| srgb8(v.clamp(0.0, 1.0)));
            [c[0], c[1], c[2], (cov[o] * 255.0 + 0.5) as u8]
        })
        .collect()
}

fn srgb8(x: f32) -> u8 {
    let s = if x <= 0.003_130_8 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (s.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}
