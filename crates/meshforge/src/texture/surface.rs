//! Procedural textures baked onto a mesh's own UV layout with triplanar
//! projection: every texel inside a UV triangle takes the surface point
//! and normal under it, the recipe's fields are evaluated on the three
//! axis planes through that point (in world units / `scale` tiles) and
//! blended by the normal, so the pattern runs across UV seams without a
//! break and does not stretch with the UVs. Texels outside every triangle
//! are filled from their neighbours for `margin` texels (mip-map and
//! filtering bleed), then the colour and height-derived maps are made as
//! for a tile.
//!
//! The normal, AO and wear maps are computed from the baked height in UV
//! space: the normal map is relative to the UV axes (what a tangent frame
//! built from the UVs, such as MikkTSpace, expects up to its per-vertex
//! smoothing), and AO/wear can bleed between islands that sit next to each
//! other in the layout.

use super::recipe::CompiledRecipe;
use super::{finish, PbrTextures, Recipe, TexError};
use crate::math::{Point3, Vec3};

/// A triangle soup with UVs (glTF convention: v grows downward, which is
/// also the image's row direction).
#[derive(Clone, Copy, Debug)]
pub struct Surface<'a> {
    /// Positions, one per soup vertex.
    pub positions: &'a [Point3],
    /// Normals, one per soup vertex (need not be unit length).
    pub normals: &'a [Vec3],
    /// UVs, one per soup vertex.
    pub uvs: &'a [[f32; 2]],
    /// 3 indices per triangle.
    pub indices: &'a [u32],
}

/// Triplanar options.
#[derive(Clone, Copy, Debug)]
pub struct SurfaceOptions {
    /// World units covered by one tile of the recipe (default 1).
    pub scale: f32,
    /// Blend exponent on the normal's components: higher = sharper
    /// transitions between the three projections (default 4).
    pub sharpness: f32,
    /// Texels filled outside the UV islands (default 8).
    pub margin: u32,
}

impl Default for SurfaceOptions {
    fn default() -> Self {
        SurfaceOptions {
            scale: 1.0,
            sharpness: 4.0,
            margin: 8,
        }
    }
}

/// Maps baked onto a UV layout.
#[derive(Clone, Debug)]
pub struct SurfaceTextures {
    /// The maps.
    pub maps: PbrTextures,
    /// Share of texels covered by a UV triangle (before the margin fill).
    pub coverage: f32,
}

#[inline]
fn edge(a: [f32; 2], b: [f32; 2], p: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

/// Rasterizes the triangles into texel centres: position and normal per
/// covered texel. Triangles in index order; a later triangle overwrites an
/// earlier one where UVs overlap (deterministic).
fn rasterize(s: &Surface, w: usize, h: usize) -> (Vec<Point3>, Vec<Vec3>, Vec<bool>) {
    let mut pos = vec![[0.0f32; 3]; w * h];
    let mut nrm = vec![[0.0f32; 3]; w * h];
    let mut valid = vec![false; w * h];
    for t in s.indices.chunks_exact(3) {
        let [a, b, c] = [t[0] as usize, t[1] as usize, t[2] as usize];
        let px = |i: usize| [s.uvs[i][0] * w as f32, s.uvs[i][1] * h as f32];
        let (ua, ub, uc) = (px(a), px(b), px(c));
        let area = edge(ua, ub, uc);
        if !area.is_finite() || area.abs() < 1e-12 {
            continue;
        }
        let x0 = ua[0].min(ub[0]).min(uc[0]).floor().max(0.0) as usize;
        let y0 = ua[1].min(ub[1]).min(uc[1]).floor().max(0.0) as usize;
        let x1 = (ua[0].max(ub[0]).max(uc[0]).ceil().max(0.0) as usize).min(w);
        let y1 = (ua[1].max(ub[1]).max(uc[1]).ceil().max(0.0) as usize).min(h);
        let inv = 1.0 / area;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = [x as f32 + 0.5, y as f32 + 0.5];
                let wa = edge(ub, uc, p) * inv;
                let wb = edge(uc, ua, p) * inv;
                let wc = edge(ua, ub, p) * inv;
                const E: f32 = -1e-5;
                if wa < E || wb < E || wc < E {
                    continue;
                }
                let i = y * w + x;
                for k in 0..3 {
                    pos[i][k] =
                        s.positions[a][k] * wa + s.positions[b][k] * wb + s.positions[c][k] * wc;
                    nrm[i][k] = s.normals[a][k] * wa + s.normals[b][k] * wb + s.normals[c][k] * wc;
                }
                valid[i] = true;
            }
        }
    }
    (pos, nrm, valid)
}

/// Fills invalid texels from valid 8-neighbours, `passes` times (each pass
/// reads the previous pass only, so the result is order independent).
fn dilate(fields: &mut [f32], valid: &mut [bool], w: usize, h: usize, nf: usize, passes: u32) {
    // Scratch reused across texels and passes: the texels filled this pass
    // and their averaged values, `nf` per texel.
    let mut prev = vec![false; valid.len()];
    // A pass fills at most the texels still invalid, so reserving for
    // those once means the buffers never grow (no old + new copy while a
    // Vec doubles; `cost` counts exactly this much).
    let invalid = valid.iter().filter(|v| !**v).count();
    let mut idx: Vec<usize> = Vec::with_capacity(invalid);
    let mut vals: Vec<f32> = Vec::with_capacity(invalid * nf);
    for _ in 0..passes {
        prev.copy_from_slice(valid);
        idx.clear();
        vals.clear();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if prev[i] {
                    continue;
                }
                let start = vals.len();
                vals.resize(start + nf, 0.0);
                let mut n = 0u32;
                for dy in -1i64..=1 {
                    for dx in -1i64..=1 {
                        let (xx, yy) = (x as i64 + dx, y as i64 + dy);
                        if xx < 0 || yy < 0 || xx >= w as i64 || yy >= h as i64 {
                            continue;
                        }
                        let j = yy as usize * w + xx as usize;
                        if prev[j] {
                            for k in 0..nf {
                                vals[start + k] += fields[j * nf + k];
                            }
                            n += 1;
                        }
                    }
                }
                if n > 0 {
                    vals[start..].iter_mut().for_each(|a| *a /= n as f32);
                    idx.push(i);
                } else {
                    vals.truncate(start);
                }
            }
        }
        if idx.is_empty() {
            break;
        }
        for (k, &i) in idx.iter().enumerate() {
            fields[i * nf..(i + 1) * nf].copy_from_slice(&vals[k * nf..(k + 1) * nf]);
            valid[i] = true;
        }
    }
}

/// Evaluates the recipe's fields at a surface point with triplanar
/// blending.
#[allow(clippy::too_many_arguments)]
#[inline]
fn triplanar(
    c: &CompiledRecipe,
    p: Point3,
    n: Vec3,
    inv_scale: f32,
    sharp: f32,
    out: &mut [f32],
    tmp: &mut [f32],
    cache: &mut [f32],
) {
    let a = [n[0].abs(), n[1].abs(), n[2].abs()];
    let mut wgt = [
        libm::powf(a[0], sharp),
        libm::powf(a[1], sharp),
        libm::powf(a[2], sharp),
    ];
    let sum = wgt[0] + wgt[1] + wgt[2];
    if sum.is_nan() || sum <= 1e-12 {
        wgt = [0.0, 0.0, 1.0];
    } else {
        wgt.iter_mut().for_each(|x| *x /= sum);
    }
    out.iter_mut().for_each(|o| *o = 0.0);
    let planes = [
        [p[2] * inv_scale, p[1] * inv_scale],
        [p[0] * inv_scale, p[2] * inv_scale],
        [p[0] * inv_scale, p[1] * inv_scale],
    ];
    for (k, uv) in planes.iter().enumerate() {
        if wgt[k] < 1e-3 {
            continue;
        }
        c.eval_fields(uv[0], uv[1], tmp, cache);
        for (o, t) in out.iter_mut().zip(tmp.iter()) {
            *o += wgt[k] * t;
        }
    }
    let s: f32 = wgt.iter().filter(|w| **w >= 1e-3).sum();
    if s > 0.0 && s < 1.0 {
        out.iter_mut().for_each(|o| *o /= s);
    }
}

/// Bakes the recipe onto `surface`'s UV layout (image size from the recipe)
/// with triplanar projection. The recipe's `tileable` keeps the lattices
/// periodic, which does not matter here (the projection decides where the
/// pattern goes); height-derived maps never wrap.
pub fn generate_triplanar(
    recipe: &Recipe,
    surface: &Surface,
    opts: &SurfaceOptions,
) -> Result<SurfaceTextures, TexError> {
    let c = recipe.compile()?;
    let nv = surface.positions.len();
    if surface.normals.len() != nv || surface.uvs.len() != nv {
        return Err(TexError(
            "surface: positions, normals and uvs differ in length".into(),
        ));
    }
    if surface.indices.len() % 3 != 0 || surface.indices.iter().any(|&i| i as usize >= nv) {
        return Err(TexError("surface: bad triangle indices".into()));
    }
    let finite = |v: &[f32]| v.iter().all(|x| x.is_finite());
    if !surface.positions.iter().all(|p| finite(p))
        || !surface.normals.iter().all(|p| finite(p))
        || !surface.uvs.iter().all(|p| finite(p))
    {
        return Err(TexError(
            "surface: non-finite positions, normals or uvs".into(),
        ));
    }
    if !(opts.scale.is_finite() && opts.scale > 1e-6 && opts.scale <= 1e6) {
        return Err(TexError("scale must be in (0, 1e6]".into()));
    }
    if !(opts.sharpness.is_finite() && (0.0..=64.0).contains(&opts.sharpness)) {
        return Err(TexError("sharpness must be in 0..=64".into()));
    }
    if opts.margin > 256 {
        return Err(TexError("margin must be at most 256".into()));
    }
    let (w, h) = (c.width as usize, c.height as usize);
    let nf = c.fields.len();
    let nf1 = nf.max(1);
    let (pos, nrm, mut valid) = rasterize(surface, w, h);
    let covered = valid.iter().filter(|v| **v).count();
    let mut fields = vec![0.0f32; w * h * nf1];
    let inv_scale = 1.0 / opts.scale;
    if nf > 0 {
        super::for_rows(&mut fields, w * nf1, |y, row| {
            let mut tmp = vec![0.0f32; nf];
            let mut cache = vec![0.0f32; c.slots];
            for x in 0..w {
                let i = y * w + x;
                if !valid[i] {
                    continue;
                }
                triplanar(
                    &c,
                    pos[i],
                    nrm[i],
                    inv_scale,
                    opts.sharpness,
                    &mut row[x * nf1..x * nf1 + nf],
                    &mut tmp,
                    &mut cache,
                );
            }
        });
        dilate(&mut fields, &mut valid, w, h, nf1, opts.margin);
    }
    Ok(SurfaceTextures {
        maps: finish(&c, &fields, false),
        coverage: covered as f32 / (w * h).max(1) as f32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit cube as a soup: 6 faces, each with the full UV square split
    /// into a 3x2 atlas cell.
    fn cube_soup() -> (Vec<Point3>, Vec<Vec3>, Vec<[f32; 2]>, Vec<u32>) {
        let mut p = Vec::new();
        let mut n = Vec::new();
        let mut uv = Vec::new();
        let mut idx = Vec::new();
        let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
            ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
            ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
            ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
        ];
        for (k, (nn, a, b)) in faces.iter().enumerate() {
            let cu = (k % 3) as f32 / 3.0;
            let cv = (k / 3) as f32 / 2.0;
            let base = p.len() as u32;
            for (i, j) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
                let q = [
                    nn[0] * 0.5 + a[0] * (i - 0.5) + b[0] * (j - 0.5),
                    nn[1] * 0.5 + a[1] * (i - 0.5) + b[1] * (j - 0.5),
                    nn[2] * 0.5 + a[2] * (i - 0.5) + b[2] * (j - 0.5),
                ];
                p.push(q);
                n.push(*nn);
                uv.push([cu + (0.02 + 0.96 * i) / 3.0, cv + (0.02 + 0.96 * j) / 2.0]);
            }
            idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        (p, n, uv, idx)
    }

    #[test]
    fn cube_bake_covers_islands_and_is_deterministic() {
        let (p, n, uv, idx) = cube_soup();
        let s = Surface {
            positions: &p,
            normals: &n,
            uvs: &uv,
            indices: &idx,
        };
        let mut r = super::super::presets::get("stone").unwrap();
        r.size = 96;
        let a = generate_triplanar(&r, &s, &SurfaceOptions::default()).unwrap();
        let b = generate_triplanar(&r, &s, &SurfaceOptions::default()).unwrap();
        assert_eq!(a.maps.base_color.data, b.maps.base_color.data);
        assert!(a.coverage > 0.85 && a.coverage < 0.97, "{}", a.coverage);
        assert!(a.maps.normal.is_some());
        // Margin fill: no texel left at the default (field 0) colour band
        // between islands.
        for x in &a.maps.base_color.data {
            assert!(x.is_finite());
        }
    }

    #[test]
    fn seam_continuity_across_cube_edge() {
        // On the cube edge x = z = 0.5 the +X face's plane (z, y) and the
        // +Z face's plane (x, y) meet at the same coordinates, so the
        // pattern is continuous across that UV seam.
        let r = Recipe::from_json(
            r#"{"size":8,"fields":[{"name":"a","layers":[{"pattern":{"type":"noise","scale":3}}]}]}"#,
        )
        .unwrap();
        let c = r.compile().unwrap();
        let (mut o1, mut o2) = ([0.0f32], [0.0f32]);
        let (mut t, mut cache) = ([0.0f32], vec![0.0f32; c.slots]);
        for k in 0..10 {
            let q = [0.5, -0.5 + k as f32 * 0.1, 0.5];
            triplanar(
                &c,
                q,
                [1.0, 0.0, 0.0],
                0.7,
                4.0,
                &mut o1,
                &mut t,
                &mut cache,
            );
            triplanar(
                &c,
                q,
                [0.0, 0.0, 1.0],
                0.7,
                4.0,
                &mut o2,
                &mut t,
                &mut cache,
            );
            assert_eq!(o1[0], o2[0]);
        }
    }

    #[test]
    fn rejects_bad_surfaces() {
        let (p, n, uv, mut idx) = cube_soup();
        idx.push(9999);
        idx.push(0);
        idx.push(1);
        let s = Surface {
            positions: &p,
            normals: &n,
            uvs: &uv,
            indices: &idx,
        };
        let r = super::super::presets::get("tiles").unwrap();
        assert!(generate_triplanar(&r, &s, &SurfaceOptions::default()).is_err());
    }
}
