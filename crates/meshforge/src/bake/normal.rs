//! Normal and height maps from a detailed ("high") surface onto a simple
//! ("low") one's UV layout: the selected-to-active bake.
//!
//! For each sample of a covered texel, the low surface point `p` and its
//! unit shading normal `n` give a ray from the cage point `p + n · e`
//! (`e` = `extrusion`) along `−n`; the first high-surface hit within
//! `max_distance` of the cage point (unlimited when 0) is the match. The
//! texel stores the high surface's interpolated normal there (several
//! samples jittered over the texel footprint are averaged), and the height
//! map the signed distance from `p` to the hit along `n` (positive: the
//! high surface lies outside the low one). A texel whose rays all miss
//! keeps the low surface's own normal (tangent value `(0, 0, 1)`) and
//! height 0, and is counted in [`NormalBake::misses`].
//!
//! Tangent space follows MikkTSpace as glTF and Blender read it
//! ([`super::tangent`]): with the interpolated, unnormalised tangent `T`,
//! normal `N` and `B = sign · cross(N, T)`, a reader rebuilds
//! `normalize(x·T + y·B + z·N)`, so the baker stores `(x, y, z)` =
//! `normalize(M⁻¹ · n_high)` with `M = [T B N]`, exactly inverting it.
//! Encoding: `rgb = xyz · 0.5 + 0.5`, green up (OpenGL / glTF / Blender).
//! Object space stores the world normal the same way.

use super::raster::bary_grad;
use super::sample::{sobol2, texel_key};
use super::tangent::corner_tangents;
use super::bvh4::{RayPacket, PACKET};
use super::{bake_bands_batch, check_memory, is_unit, check_size, BYTES_PER_TEXEL_NORMAL, dilate, BakeError, BakeImage, BakeSurface, MAX_BAKE_MARGIN};
use crate::math::{cross, dot, normalize, Point3, Vec3};
use crate::weights::bvh::RayHit;

/// Space a normal map is written in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NormalSpace {
    /// MikkTSpace tangent space of the low surface (glTF's `normalTexture`).
    #[default]
    Tangent,
    /// World (object) space.
    Object,
}

/// Normal / height bake settings.
#[derive(Clone, Debug, PartialEq)]
pub struct NormalOptions {
    /// Image width in texels.
    pub width: u32,
    /// Image height in texels.
    pub height: u32,
    /// Tangent or object space.
    pub space: NormalSpace,
    /// Cage extrusion: rays start this far out along the low normal.
    pub extrusion: f32,
    /// Longest match from the cage point; 0 = unlimited.
    pub max_distance: f32,
    /// Samples per texel, jittered over its footprint (1 = the texel centre).
    pub samples: u32,
    /// Jitter seed.
    pub seed: u64,
    /// Edge-padding rings in texels.
    pub margin: u32,
}

impl Default for NormalOptions {
    fn default() -> Self {
        NormalOptions {
            width: 1024,
            height: 1024,
            space: NormalSpace::Tangent,
            extrusion: 0.0,
            max_distance: 0.0,
            samples: 1,
            seed: 0,
            margin: 16,
        }
    }
}

/// A normal bake's result.
#[derive(Clone, Debug, PartialEq)]
pub struct NormalBake {
    /// Encoded normals, 3 channels in `[0, 1]`.
    pub normal: BakeImage,
    /// Signed height (scene units) of the high surface above the low one,
    /// 1 channel, unencoded.
    pub height: BakeImage,
    /// Baked texels whose every ray missed the high surface.
    pub misses: usize,
}

/// Solves `[a b c] · x = r` (columns `a`, `b`, `c`); `None` when singular.
fn solve3(a: Vec3, b: Vec3, c: Vec3, r: Vec3) -> Option<Vec3> {
    let bc = cross(b, c);
    let det = dot(a, bc);
    if !det.is_finite() || det.abs() <= 1e-20 {
        return None;
    }
    let inv = 1.0 / det;
    Some([dot(r, bc) * inv, dot(a, cross(r, c)) * inv, dot(a, cross(b, r)) * inv])
}

/// Bakes the normals (and heights) of the `high` surfaces onto `low`'s UV
/// layout. `high` surfaces need positions, normals and triangles (UVs unused).
pub fn bake_normal(low: &BakeSurface, high: &[&BakeSurface], opts: &NormalOptions) -> Result<NormalBake, BakeError> {
    check_size(opts.width, opts.height)?;
    check_memory(opts.width, opts.height, BYTES_PER_TEXEL_NORMAL)?;
    low.validate(true)?;
    for h in high {
        h.validate(false)?;
    }
    if high.is_empty() {
        return Err(BakeError::Invalid("high", "give at least one high surface".into()));
    }
    for (k, v) in [("extrusion", opts.extrusion), ("max_distance", opts.max_distance)] {
        if !(v.is_finite() && (0.0..=crate::MAX_COORDINATE).contains(&v)) {
            return Err(BakeError::Invalid(k, format!("must be finite and >= 0, got {v}")));
        }
    }
    if !(1..=256).contains(&opts.samples) {
        return Err(BakeError::Invalid("samples", format!("must be in 1..=256, got {}", opts.samples)));
    }
    if opts.margin > MAX_BAKE_MARGIN {
        return Err(BakeError::Invalid("margin", format!("must be in 0..={MAX_BAKE_MARGIN}, got {}", opts.margin)));
    }
    // One BVH over every high surface; normals concatenated alongside
    // (borrowed as they are when there is a single source).
    use std::borrow::Cow;
    type Source<'a> = (Cow<'a, [Point3]>, Cow<'a, [Vec3]>, Cow<'a, [[u32; 3]]>);
    let (pos, nrm, tris): Source = match high {
        [h] => (Cow::Borrowed(&h.positions[..]), Cow::Borrowed(&h.normals[..]), Cow::Borrowed(&h.tris[..])),
        _ => {
            let (mut pos, mut nrm, mut tris) = (Vec::new(), Vec::new(), Vec::new());
            for h in high {
                let off = pos.len() as u32;
                pos.extend_from_slice(&h.positions);
                nrm.extend_from_slice(&h.normals);
                tris.extend(h.tris.iter().map(|t| t.map(|i| i + off)));
            }
            (Cow::Owned(pos), Cow::Owned(nrm), Cow::Owned(tris))
        }
    };
    // Build-bound (one short ray per texel into a dense source): the linear
    // (Morton) 4-wide build is the fastest total (bench row
    // bake_normal_terrain_1k, 2M-triangle source, 4 threads: 295 ms vs
    // 405 ms on the binned-SAH tree; its rays are slower, its build far
    // quicker).
    let bvh = super::bvh4::Bvh4::new_linear(&pos, &tris);
    let tangents = match opts.space {
        NormalSpace::Tangent => corner_tangents(low),
        NormalSpace::Object => Vec::new(),
    };
    let t_max = if opts.max_distance > 0.0 { opts.max_distance } else { f32::INFINITY };
    let (w, h) = (opts.width, opts.height);
    // Channels: normal xyz (encoded), height; misses counted on the side.
    let miss_count = std::sync::atomic::AtomicUsize::new(0);
    // Per band: every texel's cage rays first, then traced in packets of
    // neighbouring rays (the same answers as one at a time), then each
    // texel's samples summed in order.
    let (data, mask) = bake_bands_batch(low, w, h, 4, |y0, tris_b, bary_b, val, mask| {
        struct Texel {
            n_low_c: Vec3,
            frame: Option<(Vec3, Vec3, Vec3)>,
            first: usize,
            count: usize,
        }
        let mut texels: Vec<(usize, Texel)> = Vec::new();
        let mut rays: Vec<(Point3, Vec3)> = Vec::new();
        // Traces the pending rays in packets, then finishes their texels.
        let flush = |texels: &mut Vec<(usize, Texel)>, rays: &mut Vec<(Point3, Vec3)>, val: &mut [f32], mask: &mut [u8]| {
            let mut hits_all: Vec<Option<RayHit>> = vec![None; rays.len()];
            let mut pk = RayPacket::default();
            for (chunk, out) in rays.chunks(PACKET).zip(hits_all.chunks_mut(PACKET)) {
                pk.clear();
                for &(o, d) in chunk {
                    pk.push(o, d, t_max);
                }
                bvh.intersect_closest_packet(&pk, out);
            }
            for (i, tx) in texels.drain(..) {
                let mut acc = [0.0f32; 3];
                let mut height = 0.0f32;
                let mut hits = 0u32;
                for hit in hits_all[tx.first..tx.first + tx.count].iter().flatten() {
                    let hv = tris[hit.tri as usize].map(|k| nrm[k as usize]);
                    let [b0, b1, b2] = hit.bary;
                    let hn = normalize([0, 1, 2].map(|c| b0 * hv[0][c] + b1 * hv[1][c] + b2 * hv[2][c]));
                    if dot(hn, hn) > 0.5 {
                        for c in 0..3 {
                            acc[c] += hn[c];
                        }
                        height += opts.extrusion - hit.t;
                        hits += 1;
                    }
                }
                let n_low_c = tx.n_low_c;
                if !is_unit(n_low_c) {
                    continue;
                }
                let world = if hits > 0 { normalize(acc) } else { n_low_c };
                let world = if dot(world, world) > 0.5 { world } else { n_low_c };
                let enc = match (opts.space, tx.frame) {
                    (NormalSpace::Object, _) => world,
                    (NormalSpace::Tangent, Some((tu, b, nu))) => {
                        if hits == 0 {
                            [0.0, 0.0, 1.0]
                        } else {
                            solve3(tu, b, nu, world).map(normalize).filter(|x| dot(*x, *x) > 0.5).unwrap_or([0.0, 0.0, 1.0])
                        }
                    }
                    (NormalSpace::Tangent, None) => [0.0, 0.0, 1.0],
                };
                let out = &mut val[i * 4..i * 4 + 4];
                for c in 0..3 {
                    out[c] = (enc[c] * 0.5 + 0.5).clamp(0.0, 1.0);
                }
                out[3] = if hits > 0 { height / hits as f32 } else { 0.0 };
                if hits == 0 {
                    miss_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                mask[i] = super::MASK_BAKED;
            }
            texels.clear();
            rays.clear();
        };
        for (i, (&t, &[c1, c2])) in tris_b.iter().zip(bary_b).enumerate() {
            if t == super::raster::EMPTY {
                continue;
            }
            let texel = y0 as u64 * w as u64 + i as u64;
            let tv = low.tris[t as usize];
            let grad = if opts.samples > 1 { bary_grad(&low.uvs, tv, w, h) } else { None };
            let key = texel_key(opts.seed, texel);
            let mut frame: Option<(Vec3, Vec3, Vec3)> = None;
            let mut n_low_c = [0.0f32; 3];
            let first = rays.len();
            for s in 0..opts.samples {
                // Sample 0 at the centre; others jittered, kept inside the triangle.
                let (mut w1, mut w2) = (c1, c2);
                if s > 0 {
                    if let Some(g) = grad {
                        let [jx, jy] = sobol2(s, key);
                        let (dx, dy) = (jx - 0.5, jy - 0.5);
                        let (a, b) = (c1 + g[0][0] * dx + g[0][1] * dy, c2 + g[1][0] * dx + g[1][1] * dy);
                        if a >= 0.0 && b >= 0.0 && a + b <= 1.0 {
                            (w1, w2) = (a, b);
                        }
                    }
                }
                let w0 = 1.0 - w1 - w2;
                let v = tv.map(|k| low.positions[k as usize]);
                let p = [0, 1, 2].map(|c| w0 * v[0][c] + w1 * v[1][c] + w2 * v[2][c]);
                let nv = tv.map(|k| low.normals[k as usize]);
                let nu = [0, 1, 2].map(|c| w0 * nv[0][c] + w1 * nv[1][c] + w2 * nv[2][c]);
                let n = normalize(nu);
                if !is_unit(n) {
                    continue;
                }
                if s == 0 {
                    n_low_c = n;
                    if opts.space == NormalSpace::Tangent {
                        let tc = [0, 1, 2].map(|k| tangents[t as usize * 3 + k]);
                        let tu = [0, 1, 2].map(|c| w0 * tc[0][c] + w1 * tc[1][c] + w2 * tc[2][c]);
                        let sign = if tc[0][3] < 0.0 { -1.0 } else { 1.0 };
                        let b = cross(nu, tu).map(|x| x * sign);
                        frame = Some((tu, b, nu));
                    }
                }
                let o = [0, 1, 2].map(|c| p[c] + n[c] * opts.extrusion);
                rays.push((o, n.map(|x| -x)));
            }
            let count = rays.len() - first;
            texels.push((i, Texel { n_low_c, frame, first, count }));
            // Bounded memory: a few thousand rays at a time.
            if rays.len() >= 16 * PACKET {
                flush(&mut texels, &mut rays, val, mask);
            }
        }
        flush(&mut texels, &mut rays, val, mask);
    });
    let misses = miss_count.into_inner();
    let n = (w * h) as usize;
    let mut ndata = Vec::with_capacity(n * 3);
    let mut hdata = Vec::with_capacity(n);
    for px in data.chunks_exact(4) {
        ndata.extend_from_slice(&px[..3]);
        hdata.push(px[3]);
    }
    drop(data);
    let mut nmask = mask.clone();
    let mut hmask = mask;
    dilate(&mut ndata, &mut nmask, w, h, 3, opts.margin);
    dilate(&mut hdata, &mut hmask, w, h, 1, opts.margin);
    Ok(NormalBake {
        normal: BakeImage { width: w, height: h, channels: 3, data: ndata, mask: nmask },
        height: BakeImage { width: w, height: h, channels: 1, data: hdata, mask: hmask },
        misses,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An n × n grid over [0,1]² at height `z(x, y)`, normals from `nz`,
    /// uv0 = (x, 1 − y).
    fn grid(n: u32, z: impl Fn(f32, f32) -> f32, nrm: impl Fn(f32, f32) -> Vec3) -> BakeSurface {
        let mut s = BakeSurface::default();
        for j in 0..=n {
            for i in 0..=n {
                let (x, y) = (i as f32 / n as f32, j as f32 / n as f32);
                s.positions.push([x, y, z(x, y)]);
                s.normals.push(nrm(x, y));
                s.uvs.push([x, 1.0 - y]);
            }
        }
        let w = n + 1;
        for j in 0..n {
            for i in 0..n {
                let v = j * w + i;
                s.tris.push([v, v + 1, v + 1 + w]);
                s.tris.push([v, v + 1 + w, v + w]);
            }
        }
        s
    }

    fn decode(img: &BakeImage, i: usize) -> Vec3 {
        let p = &img.data[i * 3..i * 3 + 3];
        [p[0] * 2.0 - 1.0, p[1] * 2.0 - 1.0, p[2] * 2.0 - 1.0]
    }

    /// Perf probe: where a 1k normal bake from a 2M-triangle source spends
    /// its time. `cargo test --release -p meshforge --lib normal::tests::perf -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn perf_split() {
        let z = |x: f32, y: f32| 0.3 * (6.0 * x).sin() * (5.0 * y).cos() + 0.02 * (80.0 * x).sin() * (74.0 * y).sin();
        let low = grid(64, |x, y| 0.3 * (6.0 * x).sin() * (5.0 * y).cos(), |_, _| [0.0, 0.0, 1.0]);
        let high = grid(1024, z, |_, _| [0.0, 0.0, 1.0]);
        let opts = NormalOptions { width: 1024, height: 1024, extrusion: 0.05, max_distance: 0.1, margin: 16, ..Default::default() };
        for _ in 0..3 {
            let t0 = std::time::Instant::now();
            let b = super::super::bvh4::Bvh4::new_linear(&high.positions, &high.tris);
            let tb = t0.elapsed();
            drop(b);
            let t0 = std::time::Instant::now();
            let t = corner_tangents(&low);
            let tt = t0.elapsed();
            drop(t);
            let t0 = std::time::Instant::now();
            let r = bake_normal(&low, &[&high], &opts).unwrap();
            let tall = t0.elapsed();
            eprintln!("normal 1k from {} tris: build {tb:?}, tangents {tt:?}, whole bake {tall:?} (misses {})", high.tris.len(), r.misses);
        }
    }

    #[test]
    fn flat_onto_flat_is_up_and_height_matches() {
        let low = grid(2, |_, _| 0.0, |_, _| [0.0, 0.0, 1.0]);
        let high = grid(8, |_, _| 0.05, |_, _| [0.0, 0.0, 1.0]);
        let opts = NormalOptions { width: 16, height: 16, extrusion: 0.1, margin: 0, ..Default::default() };
        let r = bake_normal(&low, &[&high], &opts).unwrap();
        assert_eq!(r.misses, 0);
        for i in 0..256 {
            let n = decode(&r.normal, i);
            assert!((n[2] - 1.0).abs() < 1e-3, "{n:?}");
            assert!((r.height.data[i] - 0.05).abs() < 1e-5);
        }
    }

    #[test]
    fn tilted_high_reads_back_through_the_tangent_frame() {
        // High plane tilted about y: normal (-s, 0, c). In the low quad's
        // tangent frame (T = +x, B = +y, N = +z) the stored value is the same.
        let (s, c) = (0.3f32.sin(), 0.3f32.cos());
        let low = grid(2, |_, _| 0.0, |_, _| [0.0, 0.0, 1.0]);
        let high = grid(4, |x, _| 0.2 + x * s / c, |_, _| [-s, 0.0, c]);
        for space in [NormalSpace::Tangent, NormalSpace::Object] {
            let opts = NormalOptions { width: 8, height: 8, extrusion: 1.0, margin: 0, space, samples: 4, ..Default::default() };
            let r = bake_normal(&low, &[&high], &opts).unwrap();
            for i in 0..64 {
                let n = decode(&r.normal, i);
                assert!((n[0] + s).abs() < 2e-3 && n[1].abs() < 2e-3 && (n[2] - c).abs() < 2e-3, "{space:?} {n:?}");
            }
        }
    }

    #[test]
    fn misses_keep_the_low_normal() {
        let low = grid(2, |_, _| 0.0, |_, _| [0.0, 0.0, 1.0]);
        let high = grid(2, |_, _| 5.0, |_, _| [0.0, 0.0, 1.0]);
        let opts = NormalOptions { width: 4, height: 4, extrusion: 0.1, max_distance: 1.0, margin: 0, ..Default::default() };
        let r = bake_normal(&low, &[&high], &opts).unwrap();
        assert_eq!(r.misses, 16);
        assert!(r.height.data.iter().all(|&h| h == 0.0));
        assert!((decode(&r.normal, 5)[2] - 1.0).abs() < 1e-3);
    }

    #[test]
    fn deterministic_and_rejects_bad_options() {
        let low = grid(3, |x, y| 0.1 * (x * 3.0).sin() * y, |_, _| [0.0, 0.0, 1.0]);
        let high = grid(16, |x, y| 0.1 * (x * 3.0).sin() * y + 0.01 * (y * 20.0).sin(), |x, y| normalize([0.1 * x, 0.2 * y, 1.0]));
        let o = NormalOptions { width: 16, height: 16, extrusion: 0.2, samples: 8, seed: 5, ..Default::default() };
        assert_eq!(bake_normal(&low, &[&high], &o).unwrap(), bake_normal(&low, &[&high], &o).unwrap());
        for bad in [
            NormalOptions { extrusion: -1.0, ..o.clone() },
            NormalOptions { max_distance: f32::NAN, ..o.clone() },
            NormalOptions { samples: 0, ..o.clone() },
            NormalOptions { width: 0, ..o.clone() },
        ] {
            assert!(bake_normal(&low, &[&high], &bad).is_err());
        }
        assert!(bake_normal(&low, &[], &o).is_err());
    }
}
