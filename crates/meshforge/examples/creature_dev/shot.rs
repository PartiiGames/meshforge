// A small textured software renderer for the dev loop: z-buffer, sun with
// shadow map, sky light, ground, 2x2 supersampling.
use meshforge::math::*;
pub struct Tri { pub p: [Vec3; 3], pub n: [Vec3; 3], pub uv: [[f32; 2]; 3], pub mat: usize }
pub struct Tex { pub px: Vec<u8>, pub size: usize, pub color: [f32; 3] , pub rough: f32 }
fn proj(t: &Tri, r: Vec3, u: Vec3, f: Vec3, eye: Vec3, k: f32, persp: bool, res: usize) -> Option<[[f32; 3]; 3]> {
    let mut o = [[0.0; 3]; 3];
    for i in 0..3 {
        let d = sub(t.p[i], eye);
        let z = dot(d, f);
        if persp && z < 1e-3 { return None; }
        let w = if persp { k / z } else { k };
        o[i] = [res as f32 * (0.5 + 0.5 * dot(d, r) * w), res as f32 * (0.5 - 0.5 * dot(d, u) * w), z];
    }
    Some(o)
}
fn raster(q: &[[f32; 3]; 3], res: usize, persp: bool, mut f: impl FnMut(usize, f32, [f32; 3])) {
    let e = |a: [f32; 3], b: [f32; 3], x: f32, y: f32| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
    let area = e(q[0], q[1], q[2][0], q[2][1]);
    if area.abs() < 1e-9 { return; }
    let mm = |i: usize| (q[0][i].min(q[1][i]).min(q[2][i]).floor().max(0.0) as usize, q[0][i].max(q[1][i]).max(q[2][i]).ceil().min(res as f32 - 1.0) as isize);
    let ((x0, x1), (y0, y1)) = (mm(0), mm(1));
    for y in y0 as isize..=y1 { for x in x0 as isize..=x1 {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let mut b = [e(q[1], q[2], fx, fy) / area, e(q[2], q[0], fx, fy) / area, e(q[0], q[1], fx, fy) / area];
        if b.iter().any(|&v| v < 0.0) { continue; }
        if persp { for i in 0..3 { b[i] /= q[i][2]; } let s = b[0] + b[1] + b[2]; for v in &mut b { *v /= s; } }
        let z = b[0] * q[0][2] + b[1] * q[1][2] + b[2] * q[2][2];
        f(y as usize * res + x as usize, z, b);
    } }
}
fn lin(c: f32) -> f32 { if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) } }
fn srgb(c: f32) -> f32 { if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 } }
/// Renders to an RGB image of `out` px. `dir` points from the target to the camera.
pub fn shot(tris: &[Tri], tex: &[Tex], tgt: Vec3, dir: Vec3, dist: f32, out: usize, ground: bool) -> Vec<u8> {
    let res = out * 2;
    let dir = normalize(dir);
    let eye = add(tgt, scale(dir, dist));
    let f = scale(dir, -1.0);
    let r = normalize(cross(f, [0.0, 1.0, 0.0]));
    let u = cross(r, f);
    let k = 4.0;
    // Sun and its depth map.
    let sun = normalize([0.55, 1.0, 0.75]);
    let (sr, sf) = (normalize(cross(sun, [0.0, 1.0, 0.0])), scale(sun, -1.0));
    let su = cross(sr, sf);
    let mut rad = 0.0f32;
    for t in tris { for p in t.p { rad = rad.max(length(sub(p, tgt))); } }
    let sk = 1.0 / rad; let sres = 1024;
    let mut sz = vec![f32::MAX; sres * sres];
    for t in tris { let q = proj(t, sr, su, sf, tgt, sk, false, sres).unwrap(); raster(&q, sres, false, |i, z, _| if z < sz[i] { sz[i] = z }); }
    let shade_at = |p: Vec3| -> f32 {
        let d = sub(p, tgt); let z = dot(d, sf) - 0.012 * rad; let mut s = 0.0;
        for (a, b) in [(-1.2f32, -0.6f32), (0.6, -1.2), (1.2, 0.6), (-0.6, 1.2), (0.0, 0.0)] {
            let x = sres as f32 * (0.5 + 0.5 * dot(d, sr) * sk) + a * 2.0; let y = sres as f32 * (0.5 - 0.5 * dot(d, su) * sk) + b * 2.0;
            if x < 0.0 || y < 0.0 || x >= sres as f32 || y >= sres as f32 { s += 1.0; continue; }
            if z <= sz[y as usize * sres + x as usize] { s += 1.0; }
        }
        s / 5.0
    };
    let mut zb = vec![f32::MAX; res * res];
    let mut hit: Vec<(u32, [f32; 3])> = vec![(u32::MAX, [0.0; 3]); res * res];
    for (ti, t) in tris.iter().enumerate() {
        // Back faces drawn magenta-free but visible as holes: cull like a game.
        let n = cross(sub(t.p[1], t.p[0]), sub(t.p[2], t.p[0]));
        if dot(n, sub(eye, t.p[0])) <= 0.0 { continue; }
        if let Some(q) = proj(t, r, u, f, eye, k, true, res) { raster(&q, res, true, |i, z, b| if z < zb[i] { zb[i] = z; hit[i] = (ti as u32, b); }); }
    }
    let mut img = vec![[0.0f32; 3]; res * res];
    for y in 0..res { for x in 0..res {
        let i = y * res + x;
        let (sx, sy) = ((x as f32 + 0.5) / res as f32 * 2.0 - 1.0, 1.0 - (y as f32 + 0.5) / res as f32 * 2.0);
        let ray = normalize(add(f, add(scale(r, sx / k), scale(u, sy / k))));
        let sky = [0.62, 0.74, 0.88];
        let mut c = sky;
        if ground && ray[1] < -1e-4 {
            let t = -eye[1] / ray[1]; let p = add(eye, scale(ray, t));
            let fade = (length(sub(p, tgt)) / (rad * 14.0)).min(1.0);
            let s = shade_at(p);
            let g = [0.20, 0.30, 0.13].map(|v: f32| v * (0.45 + 0.85 * s));
            c = [0, 1, 2].map(|j| g[j] + (sky[j] - g[j]) * fade * fade);
        }
        let (ti, b) = hit[i];
        if ti != u32::MAX {
            let t = &tris[ti as usize];
            let w = |v: &[Vec3; 3]| add(add(scale(v[0], b[0]), scale(v[1], b[1])), scale(v[2], b[2]));
            let (p, n) = (w(&t.p), normalize(w(&t.n)));
            let m = &tex[t.mat];
            let mut a = m.color;
            if m.size > 0 {
                let uv = [0, 1].map(|j| t.uv[0][j] * b[0] + t.uv[1][j] * b[1] + t.uv[2][j] * b[2]);
                let s = m.size as f32; let (fx, fy) = ((uv[0] * s - 0.5).clamp(0.0, s - 1.001), (uv[1] * s - 0.5).clamp(0.0, s - 1.001));
                let (ix, iy) = (fx as usize, fy as usize); let (dx, dy) = (fx - ix as f32, fy - iy as f32);
                let g = |x: usize, y: usize, j: usize| lin(m.px[(y.min(m.size-1) * m.size + x.min(m.size-1)) * 3 + j] as f32 / 255.0);
                for j in 0..3 { a[j] *= (g(ix, iy, j) * (1.0 - dx) + g(ix + 1, iy, j) * dx) * (1.0 - dy) + (g(ix, iy + 1, j) * (1.0 - dx) + g(ix + 1, iy + 1, j) * dx) * dy; }
            }
            let ndl = dot(n, sun).max(0.0); let s = if ndl > 0.0 { shade_at(p) } else { 0.0 };
            let up = 0.5 + 0.5 * n[1];
            let hv = normalize(sub(sun, ray)); let sp = dot(n, hv).max(0.0).powf(2.0 / (m.rough * m.rough).max(0.004)) * (1.0 - m.rough) * 0.9;
            let fr = (1.0 - dot(n, scale(ray, -1.0)).max(0.0)).powi(5) * (1.0 - m.rough) * 0.6;
            c = [0, 1, 2].map(|j| a[j] * (ndl * s * 1.75 * [1.0, 0.96, 0.88][j] + 0.35 * (sky[j] * up + [0.30, 0.34, 0.22][j] * (1.0 - up)) * 1.6) + sp * s + fr * sky[j]);
        }
        img[i] = c;
    } }
    let mut o = Vec::with_capacity(out * out * 3);
    for y in 0..out { for x in 0..out { for j in 0..3 {
        let s = (0..4).map(|q| srgb(img[(y * 2 + q / 2) * res + x * 2 + q % 2][j].min(1.0))).sum::<f32>() / 4.0;
        o.push((s * 255.0 + 0.5) as u8);
    } } }
    o
}
