//! Texel density: how many UV units per unit of surface each island gets
//! (`sqrt(UV area / 3D area)`; in texels per metre at a texture
//! resolution `R`, times `R`). Measure it, make it the same for every
//! island (Blender's Average Islands Scale), or set it to a target, across
//! one or several meshes. Islands scale about their own UV centre; nothing
//! is repacked (re-pack with `uv_unwrap` if islands must not overlap).

use super::UvError;
use crate::attr::AttrDomain;
use crate::handles::FaceId;
use crate::mesh::Mesh;

/// One island's numbers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IslandDensity {
    /// Smallest face id of the island.
    pub first_face: u32,
    /// 3D area.
    pub area3d: f64,
    /// UV area (unsigned).
    pub area_uv: f64,
    /// `sqrt(area_uv / area3d)`: UV units per unit of length.
    pub density: f64,
}

/// Texel density of one UV layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TexelStats {
    /// Per island, in island order (smallest face id).
    pub islands: Vec<IslandDensity>,
    /// 3D-area-weighted mean density (UV units per unit length).
    pub mean: f64,
    /// Coefficient of variation (standard deviation / mean, 3D-area
    /// weighted) of the islands' densities: 0 when all are equal.
    pub cv: f64,
    /// Smallest and largest island density.
    pub min: f64,
    /// See `min`.
    pub max: f64,
    /// [`set_texel_density`] only: islands left as they were because they
    /// hold a pinned corner ([`super::pin_layer`]).
    pub pinned_islands: usize,
}

/// Faces of each island of `layer` (faces joined where corner UVs agree
/// bit for bit), in order of their smallest face id.
fn islands(mesh: &Mesh, uv: &[[f32; 2]]) -> Vec<Vec<FaceId>> {
    let mut parent: Vec<u32> = (0..mesh.face_slots() as u32).collect();
    fn find(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            let g = p[p[x as usize] as usize];
            p[x as usize] = g;
            x = g;
        }
        x
    }
    let same = |a: usize, b: usize| uv[a].map(f32::to_bits) == uv[b].map(f32::to_bits);
    for e in mesh.edges() {
        let h = e.halfedge(0);
        let t = h.twin();
        if let (Some(f), Some(g)) = (mesh.face(h), mesh.face(t)) {
            if same(h.index(), mesh.next(t).index()) && same(mesh.next(h).index(), t.index()) {
                let (a, b) = (find(&mut parent, f.raw()), find(&mut parent, g.raw()));
                if a != b {
                    parent[a.max(b) as usize] = a.min(b);
                }
            }
        }
    }
    let mut groups: std::collections::BTreeMap<u32, Vec<FaceId>> = Default::default();
    for f in mesh.faces() {
        groups
            .entry(find(&mut parent, f.raw()))
            .or_default()
            .push(f);
    }
    groups.into_values().collect()
}

fn island_numbers(mesh: &Mesh, uv: &[[f32; 2]], faces: &[FaceId]) -> IslandDensity {
    let (mut a3, mut auv) = (0.0f64, 0.0f64);
    for &f in faces {
        let hs: Vec<_> = mesh.face_halfedges(f).collect();
        for k in 1..hs.len().saturating_sub(1) {
            let p = [hs[0], hs[k], hs[k + 1]].map(|h| {
                let q = mesh.position(mesh.from_vertex(h));
                [q[0] as f64, q[1] as f64, q[2] as f64]
            });
            let e1 = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
            let e2 = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
            let c = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            a3 += 0.5 * (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
            let u = [hs[0], hs[k], hs[k + 1]].map(|h| uv[h.index()].map(|x| x as f64));
            auv += 0.5
                * ((u[1][0] - u[0][0]) * (u[2][1] - u[0][1])
                    - (u[2][0] - u[0][0]) * (u[1][1] - u[0][1]))
                    .abs();
        }
    }
    IslandDensity {
        first_face: faces.iter().map(|f| f.raw()).min().unwrap_or(0),
        area3d: a3,
        area_uv: auv,
        density: if a3 > 0.0 { (auv / a3).sqrt() } else { 0.0 },
    }
}

fn layer<'m>(mesh: &'m Mesh, name: &str) -> Result<&'m [[f32; 2]], UvError> {
    match mesh.attr(AttrDomain::Corner, name) {
        None => Err(UvError::MissingLayer(name.into())),
        Some(a) => {
            let v = a.as_vec2().ok_or_else(|| UvError::LayerKind(name.into()))?;
            super::check_finite(mesh, name, v)?;
            Ok(v)
        }
    }
}

fn stats(islands: Vec<IslandDensity>) -> TexelStats {
    let w: f64 = islands
        .iter()
        .filter(|i| i.density > 0.0)
        .map(|i| i.area3d)
        .sum();
    let mean = if w > 0.0 {
        islands
            .iter()
            .filter(|i| i.density > 0.0)
            .map(|i| i.area3d * i.density)
            .sum::<f64>()
            / w
    } else {
        0.0
    };
    let var = if w > 0.0 {
        islands
            .iter()
            .filter(|i| i.density > 0.0)
            .map(|i| i.area3d * (i.density - mean).powi(2))
            .sum::<f64>()
            / w
    } else {
        0.0
    };
    let dens = islands
        .iter()
        .filter(|i| i.density > 0.0)
        .map(|i| i.density);
    let min = dens.clone().fold(f64::INFINITY, f64::min);
    let max = dens.fold(0.0, f64::max);
    TexelStats {
        cv: if mean > 0.0 { var.sqrt() / mean } else { 0.0 },
        mean,
        min: if min.is_finite() { min } else { 0.0 },
        max,
        islands,
        pinned_islands: 0,
    }
}

/// Texel density of every island of `layer`, and its spread.
pub fn texel_density(mesh: &Mesh, layer_name: &str) -> Result<TexelStats, UvError> {
    let uv = layer(mesh, layer_name)?;
    let isl = islands(mesh, uv);
    Ok(stats(
        isl.iter().map(|fs| island_numbers(mesh, uv, fs)).collect(),
    ))
}

/// Texel density over several meshes' islands together (one spread).
pub fn texel_density_all(meshes: &[&Mesh], layer_name: &str) -> Result<TexelStats, UvError> {
    let mut all = Vec::new();
    for m in meshes {
        all.extend(texel_density(m, layer_name)?.islands);
    }
    Ok(stats(all))
}

/// Scales every island of `layer` in each mesh about its UV centre so its
/// density becomes `target` (UV units per unit length); `None`: the
/// 3D-area-weighted mean density of all the meshes' islands together, so
/// the total UV area stays about the same (Blender's Average Islands
/// Scale). Islands with no 3D or UV area, and islands holding a pinned
/// corner ([`super::pin_layer`]; counted in `pinned_islands`), are left
/// alone. Errors (mesh unchanged) on NaN or infinite UVs, or if the new UVs
/// would leave ±[`crate::MAX_COORDINATE`]. Returns the stats after.
pub fn set_texel_density(
    meshes: &mut [&mut Mesh],
    layer_name: &str,
    target: Option<f64>,
) -> Result<TexelStats, UvError> {
    if let Some(t) = target {
        if !(t.is_finite() && t > 0.0) {
            return Err(UvError::InvalidOption(
                "target density must be positive".into(),
            ));
        }
    }
    let target = match target {
        Some(t) => t,
        None => {
            let refs: Vec<&Mesh> = meshes.iter().map(|m| &**m).collect();
            texel_density_all(&refs, layer_name)?.mean
        }
    };
    for m in meshes.iter() {
        layer(m, layer_name)?;
    }
    // Every mesh's new UVs first: nothing is written unless all of them
    // stay finite and within the coordinate limit.
    let mut outs: Vec<Vec<[f32; 2]>> = Vec::with_capacity(meshes.len());
    let mut pinned_islands = 0;
    for m in meshes.iter() {
        let uv: Vec<[f32; 2]> = layer(m, layer_name)?.to_vec();
        let pins = m
            .attr(AttrDomain::Corner, &super::pin_layer(layer_name))
            .and_then(|a| a.as_i32());
        let isl = islands(m, &uv);
        let mut out = uv.clone();
        for fs in &isl {
            let n = island_numbers(m, &uv, fs);
            if n.density <= 0.0 || target <= 0.0 {
                continue;
            }
            if pins.is_some_and(|p| {
                fs.iter()
                    .any(|&f| m.face_halfedges(f).any(|h| p[h.index()] != 0))
            }) {
                pinned_islands += 1;
                continue;
            }
            let s = target / n.density;
            // UV centre: mean of the island's corners.
            let (mut c, mut k) = ([0.0f64; 2], 0.0f64);
            for &f in fs {
                for h in m.face_halfedges(f) {
                    c[0] += uv[h.index()][0] as f64;
                    c[1] += uv[h.index()][1] as f64;
                    k += 1.0;
                }
            }
            let c = [c[0] / k, c[1] / k];
            for &f in fs {
                for h in m.face_halfedges(f) {
                    let p = uv[h.index()];
                    out[h.index()] = [
                        (c[0] + s * (p[0] as f64 - c[0])) as f32,
                        (c[1] + s * (p[1] as f64 - c[1])) as f32,
                    ];
                }
            }
        }
        let lim = crate::MAX_COORDINATE;
        if !out
            .iter()
            .flatten()
            .all(|x| x.is_finite() && x.abs() <= lim)
        {
            return Err(UvError::InvalidOption(format!(
                "this density would move UVs beyond ±{lim:e}"
            )));
        }
        outs.push(out);
    }
    let mut after = Vec::new();
    for (m, out) in meshes.iter_mut().zip(outs) {
        m.attr_mut(AttrDomain::Corner, layer_name)
            .and_then(|a| a.as_vec2_mut())
            .expect("checked")
            .copy_from_slice(&out);
        after.extend(texel_density(m, layer_name)?.islands);
    }
    let mut st = stats(after);
    st.pinned_islands = pinned_islands;
    Ok(st)
}
